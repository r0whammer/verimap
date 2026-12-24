//! Text from an on-screen keyboard.
//!
//! winit 0.30 shows the Android keyboard but drops the text it sends. The
//! Android side therefore reports the keyboard's text each frame, and the
//! difference is passed on as ordinary typing.

use eframe::egui::{Event, Key, Modifiers};

/// An on-screen keyboard that edits its own copy of the text.
pub trait SoftKeyboard {
    /// The keyboard's current text.
    fn text(&self) -> String;
    /// Replace the keyboard's text, for example when a field gets focus.
    fn set_text(&self, text: &str);
}

/// Follows a soft keyboard and turns its changes into typing.
#[derive(Default)]
pub struct KeyboardBridge {
    keyboard: Option<Box<dyn SoftKeyboard>>,
    /// Text seen last, while a field has focus.
    seen: Option<String>,
}

impl KeyboardBridge {
    /// Use `keyboard` as the source of text.
    pub fn new(keyboard: Box<dyn SoftKeyboard>) -> Self {
        Self {
            keyboard: Some(keyboard),
            seen: None,
        }
    }

    /// Typing since the last call. `field` is the text of the focused field.
    pub fn poll(&mut self, field: Option<&str>) -> Vec<Event> {
        let Some(keyboard) = &self.keyboard else {
            return Vec::new();
        };
        let Some(field) = field else {
            self.seen = None;
            return Vec::new();
        };
        let Some(seen) = &mut self.seen else {
            keyboard.set_text(field);
            self.seen = Some(field.to_owned());
            return Vec::new();
        };
        let now = keyboard.text();
        let events = typing(seen, &now);
        *seen = now;
        events
    }
}

/// The key presses that turn `old` into `new`, with the cursor at the end.
fn typing(old: &str, new: &str) -> Vec<Event> {
    let kept = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = old.chars().count().saturating_sub(kept);
    let added: String = new.chars().skip(kept).collect();

    let mut events = Vec::with_capacity(removed * 2 + 1);
    for _ in 0..removed {
        for pressed in [true, false] {
            events.push(Event::Key {
                key: Key::Backspace,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
    }
    if !added.is_empty() {
        events.push(Event::Text(added));
    }
    events
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;

    /// What a text field holds after the events.
    fn replay(start: &str, events: &[Event]) -> String {
        let mut text = start.to_owned();
        for event in events {
            match event {
                Event::Text(added) => text.push_str(added),
                Event::Key { pressed: true, .. } => {
                    text.pop();
                }
                _ => {}
            }
        }
        text
    }

    #[test]
    fn typing_reproduces_every_change() {
        for (old, new) in [
            ("", "D"),
            ("Do", "Door"),
            ("Dor", "Door"),
            ("Door", ""),
            ("Fenetre", "Fenêtre"),
            ("same", "same"),
            ("desk", "Desk 🪑"),
        ] {
            assert_eq!(replay(old, &typing(old, new)), new, "{old:?} to {new:?}");
        }
        assert!(typing("same", "same").is_empty());
    }

    struct Fake(Rc<RefCell<String>>);
    impl SoftKeyboard for Fake {
        fn text(&self) -> String {
            self.0.borrow().clone()
        }
        fn set_text(&self, text: &str) {
            *self.0.borrow_mut() = text.to_owned();
        }
    }

    #[test]
    fn bridge_starts_from_the_field_and_forgets_it_when_focus_leaves() {
        let text = Rc::new(RefCell::new("left over".to_owned()));
        let mut bridge = KeyboardBridge::new(Box::new(Fake(text.clone())));
        assert!(bridge.poll(None).is_empty());
        assert!(bridge.poll(Some("Do")).is_empty());
        assert_eq!(*text.borrow(), "Do");
        text.borrow_mut().push('g');
        assert_eq!(bridge.poll(Some("Do")), vec![Event::Text("g".into())]);
        assert!(bridge.poll(Some("Dog")).is_empty());
        assert!(bridge.poll(None).is_empty());
        assert!(bridge.poll(Some("")).is_empty());
        assert_eq!(*text.borrow(), "");
    }

    #[test]
    fn without_a_soft_keyboard_nothing_happens() {
        assert!(KeyboardBridge::default().poll(Some("a")).is_empty());
    }
}
