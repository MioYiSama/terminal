//! Translate GPUI keyboard and mouse input into the `vt` crate's
//! vocabulary, and terminal pointer shapes into GPUI's.

use gpui::{CursorStyle, Keystroke, Modifiers, NavigationDirection};

use vt::{Key, KeyAction, KeyInput, Mods, MouseButton, MouseShape};

/// Map GPUI's logical key name to the physical key libghostty expects. GPUI
/// reports the US-layout character for letter/digit/punctuation keys.
fn physical_key(key: &str) -> Key {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        return Key::from_us_char(c).unwrap_or(Key::Unidentified);
    }
    match key {
        "space" => Key::Space,
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "up" => Key::ArrowUp,
        "down" => Key::ArrowDown,
        "left" => Key::ArrowLeft,
        "right" => Key::ArrowRight,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        "f13" => Key::F13,
        "f14" => Key::F14,
        "f15" => Key::F15,
        "f16" => Key::F16,
        "f17" => Key::F17,
        "f18" => Key::F18,
        "f19" => Key::F19,
        "f20" => Key::F20,
        "f21" => Key::F21,
        "f22" => Key::F22,
        "f23" => Key::F23,
        "f24" => Key::F24,
        "f25" => Key::F25,
        _ => Key::Unidentified,
    }
}

pub fn mods(modifiers: &Modifiers) -> Mods {
    Mods {
        shift: modifiers.shift,
        ctrl: modifiers.control,
        alt: modifiers.alt,
        super_key: modifiers.platform,
    }
}

/// Keys that never produce text and always go through the key encoder.
fn is_function_key(key: &str) -> bool {
    matches!(
        key,
        "enter"
            | "tab"
            | "backspace"
            | "escape"
            | "delete"
            | "insert"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "up"
            | "down"
            | "left"
            | "right"
    ) || (key.len() >= 2 && key.starts_with('f') && key[1..].bytes().all(|b| b.is_ascii_digit()))
}

/// The text a keystroke would type, excluding control characters.
fn printable(text: &str) -> Option<&str> {
    (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
}

/// Decide whether a key press is encoded by libghostty (`Some`) or left to
/// the platform text input system (`None`), which delivers typed text and
/// IME commits through the input handler.
pub fn encodable<'a>(keystroke: &'a Keystroke, owned_text: &'a mut String) -> Option<KeyInput<'a>> {
    let m = &keystroke.modifiers;
    // Cmd / Super / Win shortcuts belong to the app and the OS.
    if m.platform {
        return None;
    }

    let key = keystroke.key.as_str();
    let produced = keystroke.key_char.as_deref().and_then(printable);
    let function = is_function_key(key);

    let encode = if function {
        true
    } else if m.control && m.alt && produced.is_some_and(|text| text != key) {
        // AltGr on Windows/Linux is reported as Ctrl+Alt; the character it
        // produces is text, not a control sequence.
        false
    } else if m.control {
        true
    } else if m.alt {
        // macOS Option composes characters (é, ß, …) through the input
        // system. Elsewhere, and for Option keys that produce nothing, Alt
        // acts as Meta.
        !cfg!(target_os = "macos") || produced.is_none()
    } else {
        // Plain and shifted keys type text via the input handler.
        false
    };
    if !encode {
        return None;
    }

    let unshifted = unshifted(key);

    // The encoder wants the text before Ctrl/Alt transformations: the
    // shifted character for Shift, the plain key otherwise.
    let text: &str = if function {
        ""
    } else if m.alt || m.control {
        owned_text.clear();
        match unshifted {
            Some(c) if m.shift => match shifted_symbol(c) {
                Some(symbol) => owned_text.push(symbol),
                None => owned_text.extend(c.to_uppercase()),
            },
            Some(c) => owned_text.push(c),
            None => {}
        }
        let owned_text: &'a String = owned_text;
        owned_text.as_str()
    } else {
        produced.unwrap_or("")
    };

    Some(KeyInput {
        action: KeyAction::Press,
        key: physical_key(key),
        mods: mods(m),
        text,
        unshifted,
    })
}

/// A key that typed `text` through the platform text input system, for
/// programs that want text keys as escape codes too.
pub fn text_key<'a>(keystroke: &Keystroke, text: &'a str) -> KeyInput<'a> {
    let key = keystroke.key.as_str();
    KeyInput {
        action: KeyAction::Press,
        key: physical_key(key),
        mods: mods(&keystroke.modifiers),
        text,
        unshifted: unshifted(key),
    }
}

/// The character GPUI's key name stands for, if it is one.
fn unshifted(key: &str) -> Option<char> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ if key == "space" => Some(' '),
        _ => None,
    }
}

/// The symbol Shift turns US-layout digit or punctuation key `c` into, as
/// GPUI names those keys by their unshifted character. Letters are
/// uppercased instead.
fn shifted_symbol(c: char) -> Option<char> {
    Some(match c {
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '`' => '~',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        _ => return None,
    })
}

/// macOS word movement: Option+Left/Right sends the legacy Meta-b / Meta-f
/// sequences, matching Terminal.app and Ghostty's default keybindings.
pub fn word_move(keystroke: &Keystroke) -> Option<&'static [u8]> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let m = &keystroke.modifiers;
    if !m.alt || m.shift || m.control || m.platform {
        return None;
    }
    match keystroke.key.as_str() {
        "left" => Some(b"\x1bb"),
        "right" => Some(b"\x1bf"),
        _ => None,
    }
}

/// The arrow key `up` or down, unmodified, as alternate scroll sends it.
pub fn arrow(up: bool) -> KeyInput<'static> {
    KeyInput {
        action: KeyAction::Press,
        key: if up { Key::ArrowUp } else { Key::ArrowDown },
        mods: Mods::default(),
        text: "",
        unshifted: None,
    }
}

/// The platform pointer for a terminal pointer shape (W3C cursor names).
/// Shapes without a counterpart fall back to the arrow.
pub fn cursor_style(shape: MouseShape) -> CursorStyle {
    match shape {
        MouseShape::Text => CursorStyle::IBeam,
        MouseShape::VerticalText => CursorStyle::IBeamCursorForVerticalLayout,
        MouseShape::Pointer => CursorStyle::PointingHand,
        MouseShape::ContextMenu => CursorStyle::ContextualMenu,
        MouseShape::Cell | MouseShape::Crosshair => CursorStyle::Crosshair,
        MouseShape::Alias => CursorStyle::DragLink,
        MouseShape::Copy => CursorStyle::DragCopy,
        MouseShape::NoDrop | MouseShape::NotAllowed => CursorStyle::OperationNotAllowed,
        MouseShape::Grab => CursorStyle::OpenHand,
        MouseShape::Grabbing | MouseShape::Move | MouseShape::AllScroll => CursorStyle::ClosedHand,
        MouseShape::ColResize => CursorStyle::ResizeColumn,
        MouseShape::RowResize => CursorStyle::ResizeRow,
        MouseShape::WResize => CursorStyle::ResizeLeft,
        MouseShape::EResize => CursorStyle::ResizeRight,
        MouseShape::EwResize => CursorStyle::ResizeLeftRight,
        MouseShape::NResize => CursorStyle::ResizeUp,
        MouseShape::SResize => CursorStyle::ResizeDown,
        MouseShape::NsResize => CursorStyle::ResizeUpDown,
        MouseShape::NwResize | MouseShape::SeResize | MouseShape::NwseResize => {
            CursorStyle::ResizeUpLeftDownRight
        }
        MouseShape::NeResize | MouseShape::SwResize | MouseShape::NeswResize => {
            CursorStyle::ResizeUpRightDownLeft
        }
        _ => CursorStyle::Arrow,
    }
}

pub fn mouse_button(button: gpui::MouseButton) -> MouseButton {
    match button {
        gpui::MouseButton::Left => MouseButton::Left,
        gpui::MouseButton::Right => MouseButton::Right,
        gpui::MouseButton::Middle => MouseButton::Middle,
        gpui::MouseButton::Navigate(NavigationDirection::Back) => MouseButton::Eight,
        gpui::MouseButton::Navigate(NavigationDirection::Forward) => MouseButton::Nine,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keystroke(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        }
    }

    #[test]
    fn option_arrows_move_by_word_on_macos() {
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let left = keystroke("left", alt);
        let right = keystroke("right", alt);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(word_move(&left), Some(b"\x1bb".as_slice()));
            assert_eq!(word_move(&right), Some(b"\x1bf".as_slice()));
            for modifiers in [
                Modifiers {
                    alt: true,
                    shift: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    alt: true,
                    control: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    alt: true,
                    platform: true,
                    ..Modifiers::default()
                },
            ] {
                assert_eq!(word_move(&keystroke("left", modifiers)), None);
            }
            assert_eq!(word_move(&keystroke("b", alt)), None);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = right;
            assert_eq!(word_move(&left), None);
        }
    }
}
