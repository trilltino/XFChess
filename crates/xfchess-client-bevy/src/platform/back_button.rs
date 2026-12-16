//! Android's Back gesture arrives as the logical key `BrowserBack`, while every
//! menu, dialog and in-game handler listens for `KeyCode::Escape`. Mirroring Back
//! onto Escape for one frame lets all of them work on a phone unchanged.

use bevy::input::keyboard::Key;
use bevy::prelude::*;

/// Presses Escape on the frame Back is pressed and releases it on the next one.
pub fn mirror_back_to_escape(
    keys: &ButtonInput<Key>,
    codes: &mut ButtonInput<KeyCode>,
    held: &mut bool,
) {
    if *held {
        codes.release(KeyCode::Escape);
        *held = false;
    }
    if keys.just_pressed(Key::BrowserBack) {
        codes.press(KeyCode::Escape);
        *held = true;
    }
}

#[cfg(target_os = "android")]
pub(super) fn back_as_escape(
    keys: Res<ButtonInput<Key>>,
    mut codes: ResMut<ButtonInput<KeyCode>>,
    mut held: Local<bool>,
) {
    mirror_back_to_escape(&keys, &mut codes, &mut held);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_presses_escape_for_one_frame() {
        let mut keys = ButtonInput::<Key>::default();
        let mut codes = ButtonInput::<KeyCode>::default();
        let mut held = false;

        keys.press(Key::BrowserBack);
        mirror_back_to_escape(&keys, &mut codes, &mut held);
        assert!(codes.just_pressed(KeyCode::Escape));

        // Next frame: Bevy clears the just-pressed flags, then the mirror releases.
        keys.clear();
        codes.clear();
        mirror_back_to_escape(&keys, &mut codes, &mut held);
        assert!(!codes.pressed(KeyCode::Escape));
        assert!(codes.just_released(KeyCode::Escape));
    }

    #[test]
    fn other_keys_do_nothing() {
        let mut keys = ButtonInput::<Key>::default();
        let mut codes = ButtonInput::<KeyCode>::default();
        let mut held = false;
        keys.press(Key::Enter);
        mirror_back_to_escape(&keys, &mut codes, &mut held);
        assert!(!codes.pressed(KeyCode::Escape));
    }
}
