//! Soft-keyboard text for egui on Android.
//!
//! GameActivity routes on-screen keyboard input through its own text buffer
//! (GameTextInput) and reports changes as `InputEvent::TextEvent`, which winit
//! 0.30 drops, so typed characters never reach egui. While egui has a text field
//! focused, the Android system below reads that buffer every frame and replays
//! each change into egui as Backspace presses followed by inserted text.
//!
//! The buffer is cleared whenever a field gains focus, so it only ever holds what
//! was typed during this focus. Text the field already had is edited through the
//! keyboard's delete key, which the keyboard sends as a key event once its own
//! buffer is empty.

/// How to turn `old` into `new` by deleting characters at the end and then typing:
/// the number of Backspace presses and the text to insert after them.
pub fn text_delta(old: &str, new: &str) -> (usize, String) {
    let common = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let backspaces = old.chars().count() - common;
    let insert: String = new.chars().skip(common).collect();
    (backspaces, insert)
}

/// Splits inserted text at line breaks: a single-line field submits on Enter
/// rather than taking a newline character.
pub fn split_enter(insert: &str) -> Vec<TypedChunk<'_>> {
    let mut out = Vec::new();
    let mut rest = insert;
    while let Some(index) = rest.find('\n') {
        if index > 0 {
            out.push(TypedChunk::Text(&rest[..index]));
        }
        out.push(TypedChunk::Enter);
        rest = &rest[index + 1..];
    }
    if !rest.is_empty() {
        out.push(TypedChunk::Text(rest));
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum TypedChunk<'a> {
    Text(&'a str),
    Enter,
}

#[cfg(target_os = "android")]
pub(super) use android_bridge::soft_keyboard_bridge;

#[cfg(target_os = "android")]
mod android_bridge {
    use super::{split_enter, text_delta, TypedChunk};
    use bevy::prelude::*;
    use bevy_egui::egui;
    use bevy_egui::input::{EguiContextImeState, EguiInputEvent};
    use bevy_egui::PrimaryEguiContext;

    #[derive(Default)]
    pub struct SoftKeyboardState {
        active: bool,
        last_text: String,
    }

    fn key(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    pub fn soft_keyboard_bridge(
        mut state: Local<SoftKeyboardState>,
        contexts: Query<(Entity, &EguiContextImeState), With<PrimaryEguiContext>>,
        mut events: MessageWriter<EguiInputEvent>,
    ) {
        let Some(app) = bevy::android::ANDROID_APP.get() else {
            return;
        };
        let Ok((context, ime)) = contexts.single() else {
            return;
        };

        if !ime.is_ime_allowed {
            if state.active {
                state.active = false;
                state.last_text.clear();
            }
            return;
        }

        if !state.active {
            // A field just took focus: start from an empty keyboard buffer.
            state.active = true;
            state.last_text.clear();
            app.set_text_input_state(Default::default());
            return;
        }

        let text = app.text_input_state().text;
        if text == state.last_text {
            return;
        }
        let (backspaces, insert) = text_delta(&state.last_text, &text);
        for _ in 0..backspaces {
            events.write(EguiInputEvent {
                context,
                event: key(egui::Key::Backspace, true),
            });
            events.write(EguiInputEvent {
                context,
                event: key(egui::Key::Backspace, false),
            });
        }
        for chunk in split_enter(&insert) {
            match chunk {
                TypedChunk::Text(text) => {
                    events.write(EguiInputEvent {
                        context,
                        event: egui::Event::Text(text.to_string()),
                    });
                }
                TypedChunk::Enter => {
                    events.write(EguiInputEvent {
                        context,
                        event: key(egui::Key::Enter, true),
                    });
                    events.write(EguiInputEvent {
                        context,
                        event: key(egui::Key::Enter, false),
                    });
                }
            }
        }
        state.last_text = text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_appends() {
        assert_eq!(text_delta("ab", "abc"), (0, "c".to_string()));
    }

    #[test]
    fn deleting_presses_backspace() {
        assert_eq!(text_delta("abc", "a"), (2, String::new()));
    }

    #[test]
    fn autocorrect_replaces_the_changed_tail() {
        assert_eq!(text_delta("teh", "the "), (2, "he ".to_string()));
    }

    #[test]
    fn multibyte_characters_count_as_one_backspace() {
        assert_eq!(text_delta("café", "caf"), (1, String::new()));
        assert_eq!(text_delta("", "é♞"), (0, "é♞".to_string()));
    }

    #[test]
    fn enter_is_split_out_of_inserted_text() {
        assert_eq!(
            split_enter("ab\ncd\n"),
            vec![
                TypedChunk::Text("ab"),
                TypedChunk::Enter,
                TypedChunk::Text("cd"),
                TypedChunk::Enter
            ]
        );
        assert_eq!(split_enter("\n"), vec![TypedChunk::Enter]);
    }
}
