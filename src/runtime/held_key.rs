//! Telling a key that is held down from one that is pressed again

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// How soon the same key has to come again to be the same press.
///
/// It has to outlast the longest gap inside a hold, which is the one before a keyboard
/// starts to repeat: up to about a second on Windows at its longest setting, and 660 ms
/// by default on X11. The gaps after that are far shorter. A keyboard set to wait longer
/// than this gets one action too many, and no more, since every press restarts the wait.
const WITHIN: Duration = Duration::from_millis(1200);

/// The last key that went down, and when it last did.
///
/// A terminal does not say that a key is held. It sends the key again and again, each time
/// as an ordinary press, so how close together they come is all there is to go on (#543).
/// Somebody who presses one key twice within [`WITHIN`] is therefore taken to hold it.
/// Any other key in between settles that they are not.
#[derive(Debug, Default)]
pub(super) struct HeldKey {
    last: Option<(KeyCode, KeyModifiers, Instant)>,
}

impl HeldKey {
    /// Record that `key` went down at `now`, and say whether it was down already.
    ///
    /// Every key has to come through here, including one that does nothing: it is what
    /// ends the hold of the key before it.
    pub(super) fn press(&mut self, key: KeyEvent, now: Instant) -> bool {
        let held = self.last.is_some_and(|(code, modifiers, at)| {
            (code, modifiers) == (key.code, key.modifiers)
                && now.saturating_duration_since(at) <= WITHIN
        });
        self.last = Some((key.code, key.modifiers, now));

        held
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    /// What `press` says of each of these, pressed this many milliseconds from the start.
    fn held(presses: &[(char, u64)]) -> Vec<bool> {
        let start = Instant::now();
        let mut held_key = HeldKey::default();

        presses
            .iter()
            .map(|&(c, at)| {
                let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
                held_key.press(key, start + Duration::from_millis(at))
            })
            .collect()
    }

    /// The last press is further from the first than [`WITHIN`], so this also fails if the
    /// wait is measured from the start of the hold.
    #[test]
    fn a_key_stays_held_for_as_long_as_it_repeats() {
        assert_eq!(
            held(&[('f', 0), ('f', 1000), ('f', 1030), ('f', 1060), ('f', 2000)]),
            [false, true, true, true, true]
        );
    }

    #[test]
    fn a_key_pressed_again_after_a_pause_is_not_held() {
        assert_eq!(held(&[('f', 0), ('f', 1201)]), [false, false]);
    }

    #[test]
    fn another_key_in_between_ends_the_hold() {
        assert_eq!(
            held(&[('f', 0), ('j', 50), ('f', 100)]),
            [false, false, false]
        );
    }

    #[test]
    fn the_same_key_with_another_modifier_is_another_key() {
        let now = Instant::now();
        let mut held_key = HeldKey::default();
        let w = |modifiers| KeyEvent::new(KeyCode::Char('w'), modifiers);

        assert!(!held_key.press(w(KeyModifiers::NONE), now));
        assert!(!held_key.press(w(KeyModifiers::CONTROL), now));
    }
}
