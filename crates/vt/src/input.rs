//! Key, mouse and focus input encoders.

use core::{mem, ptr};

use ghostty_sys::*;

use super::Terminal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Press,
    Release,
    Repeat,
}

impl KeyAction {
    fn raw(self) -> GhosttyKeyAction {
        match self {
            Self::Press => GHOSTTY_KEY_ACTION_PRESS,
            Self::Release => GHOSTTY_KEY_ACTION_RELEASE,
            Self::Repeat => GHOSTTY_KEY_ACTION_REPEAT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

impl MouseAction {
    fn raw(self) -> GhosttyMouseAction {
        match self {
            Self::Press => GHOSTTY_MOUSE_ACTION_PRESS,
            Self::Release => GHOSTTY_MOUSE_ACTION_RELEASE,
            Self::Motion => GHOSTTY_MOUSE_ACTION_MOTION,
        }
    }
}

/// Mouse buttons as the terminal numbers them. `Four` to `Seven` are wheel
/// steps up, down, left and right; `Eight` and `Nine` are the back and
/// forward side buttons, as X11 and xterm number them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Four,
    Five,
    Six,
    Seven,
    Eight,
    Nine,
}

impl MouseButton {
    fn raw(self) -> GhosttyMouseButton {
        match self {
            Self::Left => GHOSTTY_MOUSE_BUTTON_LEFT,
            Self::Right => GHOSTTY_MOUSE_BUTTON_RIGHT,
            Self::Middle => GHOSTTY_MOUSE_BUTTON_MIDDLE,
            Self::Four => GHOSTTY_MOUSE_BUTTON_FOUR,
            Self::Five => GHOSTTY_MOUSE_BUTTON_FIVE,
            Self::Six => GHOSTTY_MOUSE_BUTTON_SIX,
            Self::Seven => GHOSTTY_MOUSE_BUTTON_SEVEN,
            Self::Eight => GHOSTTY_MOUSE_BUTTON_EIGHT,
            Self::Nine => GHOSTTY_MOUSE_BUTTON_NINE,
        }
    }
}

/// Declares [`Key`] and its mapping to libghostty's key codes in one table.
macro_rules! keys {
    ($($name:ident => $raw:ident,)*) => {
        /// Physical keys, named after the key in that position on a US
        /// layout (W3C UI Events `code` values).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum Key {
            $($name,)*
        }

        impl Key {
            fn raw(self) -> GhosttyKey {
                match self {
                    $(Self::$name => $raw,)*
                }
            }
        }
    };
}

keys! {
    Unidentified => GHOSTTY_KEY_UNIDENTIFIED,
    A => GHOSTTY_KEY_A,
    B => GHOSTTY_KEY_B,
    C => GHOSTTY_KEY_C,
    D => GHOSTTY_KEY_D,
    E => GHOSTTY_KEY_E,
    F => GHOSTTY_KEY_F,
    G => GHOSTTY_KEY_G,
    H => GHOSTTY_KEY_H,
    I => GHOSTTY_KEY_I,
    J => GHOSTTY_KEY_J,
    K => GHOSTTY_KEY_K,
    L => GHOSTTY_KEY_L,
    M => GHOSTTY_KEY_M,
    N => GHOSTTY_KEY_N,
    O => GHOSTTY_KEY_O,
    P => GHOSTTY_KEY_P,
    Q => GHOSTTY_KEY_Q,
    R => GHOSTTY_KEY_R,
    S => GHOSTTY_KEY_S,
    T => GHOSTTY_KEY_T,
    U => GHOSTTY_KEY_U,
    V => GHOSTTY_KEY_V,
    W => GHOSTTY_KEY_W,
    X => GHOSTTY_KEY_X,
    Y => GHOSTTY_KEY_Y,
    Z => GHOSTTY_KEY_Z,
    Digit0 => GHOSTTY_KEY_DIGIT_0,
    Digit1 => GHOSTTY_KEY_DIGIT_1,
    Digit2 => GHOSTTY_KEY_DIGIT_2,
    Digit3 => GHOSTTY_KEY_DIGIT_3,
    Digit4 => GHOSTTY_KEY_DIGIT_4,
    Digit5 => GHOSTTY_KEY_DIGIT_5,
    Digit6 => GHOSTTY_KEY_DIGIT_6,
    Digit7 => GHOSTTY_KEY_DIGIT_7,
    Digit8 => GHOSTTY_KEY_DIGIT_8,
    Digit9 => GHOSTTY_KEY_DIGIT_9,
    Backquote => GHOSTTY_KEY_BACKQUOTE,
    Backslash => GHOSTTY_KEY_BACKSLASH,
    BracketLeft => GHOSTTY_KEY_BRACKET_LEFT,
    BracketRight => GHOSTTY_KEY_BRACKET_RIGHT,
    Comma => GHOSTTY_KEY_COMMA,
    Equal => GHOSTTY_KEY_EQUAL,
    Minus => GHOSTTY_KEY_MINUS,
    Period => GHOSTTY_KEY_PERIOD,
    Quote => GHOSTTY_KEY_QUOTE,
    Semicolon => GHOSTTY_KEY_SEMICOLON,
    Slash => GHOSTTY_KEY_SLASH,
    Space => GHOSTTY_KEY_SPACE,
    Enter => GHOSTTY_KEY_ENTER,
    Tab => GHOSTTY_KEY_TAB,
    Backspace => GHOSTTY_KEY_BACKSPACE,
    Escape => GHOSTTY_KEY_ESCAPE,
    Delete => GHOSTTY_KEY_DELETE,
    Insert => GHOSTTY_KEY_INSERT,
    Home => GHOSTTY_KEY_HOME,
    End => GHOSTTY_KEY_END,
    PageUp => GHOSTTY_KEY_PAGE_UP,
    PageDown => GHOSTTY_KEY_PAGE_DOWN,
    ArrowUp => GHOSTTY_KEY_ARROW_UP,
    ArrowDown => GHOSTTY_KEY_ARROW_DOWN,
    ArrowLeft => GHOSTTY_KEY_ARROW_LEFT,
    ArrowRight => GHOSTTY_KEY_ARROW_RIGHT,
    F1 => GHOSTTY_KEY_F1,
    F2 => GHOSTTY_KEY_F2,
    F3 => GHOSTTY_KEY_F3,
    F4 => GHOSTTY_KEY_F4,
    F5 => GHOSTTY_KEY_F5,
    F6 => GHOSTTY_KEY_F6,
    F7 => GHOSTTY_KEY_F7,
    F8 => GHOSTTY_KEY_F8,
    F9 => GHOSTTY_KEY_F9,
    F10 => GHOSTTY_KEY_F10,
    F11 => GHOSTTY_KEY_F11,
    F12 => GHOSTTY_KEY_F12,
    F13 => GHOSTTY_KEY_F13,
    F14 => GHOSTTY_KEY_F14,
    F15 => GHOSTTY_KEY_F15,
    F16 => GHOSTTY_KEY_F16,
    F17 => GHOSTTY_KEY_F17,
    F18 => GHOSTTY_KEY_F18,
    F19 => GHOSTTY_KEY_F19,
    F20 => GHOSTTY_KEY_F20,
    F21 => GHOSTTY_KEY_F21,
    F22 => GHOSTTY_KEY_F22,
    F23 => GHOSTTY_KEY_F23,
    F24 => GHOSTTY_KEY_F24,
    F25 => GHOSTTY_KEY_F25,
}

impl Key {
    /// The key that types `c` unshifted on a US layout: a lowercase letter,
    /// a digit, punctuation or space.
    pub fn from_us_char(c: char) -> Option<Self> {
        const LETTERS: [Key; 26] = [
            Key::A,
            Key::B,
            Key::C,
            Key::D,
            Key::E,
            Key::F,
            Key::G,
            Key::H,
            Key::I,
            Key::J,
            Key::K,
            Key::L,
            Key::M,
            Key::N,
            Key::O,
            Key::P,
            Key::Q,
            Key::R,
            Key::S,
            Key::T,
            Key::U,
            Key::V,
            Key::W,
            Key::X,
            Key::Y,
            Key::Z,
        ];
        const DIGITS: [Key; 10] = [
            Key::Digit0,
            Key::Digit1,
            Key::Digit2,
            Key::Digit3,
            Key::Digit4,
            Key::Digit5,
            Key::Digit6,
            Key::Digit7,
            Key::Digit8,
            Key::Digit9,
        ];
        Some(match c {
            'a'..='z' => LETTERS[usize::from(c as u8 - b'a')],
            '0'..='9' => DIGITS[usize::from(c as u8 - b'0')],
            '`' => Self::Backquote,
            '\\' => Self::Backslash,
            '[' => Self::BracketLeft,
            ']' => Self::BracketRight,
            ',' => Self::Comma,
            '=' => Self::Equal,
            '-' => Self::Minus,
            '.' => Self::Period,
            '\'' => Self::Quote,
            ';' => Self::Semicolon,
            '/' => Self::Slash,
            ' ' => Self::Space,
            _ => return None,
        })
    }
}

/// Modifier keys held during a key or mouse event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Cmd on macOS, the Windows key elsewhere.
    pub super_key: bool,
}

impl Mods {
    fn raw(self) -> GhosttyMods {
        let mut mods = 0;
        if self.shift {
            mods |= GHOSTTY_MODS_SHIFT;
        }
        if self.ctrl {
            mods |= GHOSTTY_MODS_CTRL;
        }
        if self.alt {
            mods |= GHOSTTY_MODS_ALT;
        }
        if self.super_key {
            mods |= GHOSTTY_MODS_SUPER;
        }
        mods as GhosttyMods
    }
}

pub struct KeyEncoder {
    encoder: GhosttyKeyEncoder,
    event: GhosttyKeyEvent,
}

pub struct KeyInput<'a> {
    pub action: KeyAction,
    pub key: Key,
    pub mods: Mods,
    /// Text the key produces without Ctrl/Meta applied; empty for keys that
    /// do not produce text.
    pub text: &'a str,
    pub unshifted: Option<char>,
}

impl KeyEncoder {
    pub fn new() -> Self {
        let mut encoder = ptr::null_mut();
        let mut event = ptr::null_mut();
        // SAFETY: Constructors use the default allocator and distinct live output pointers.
        unsafe {
            assert_eq!(
                ghostty_key_encoder_new(ptr::null(), &raw mut encoder),
                GHOSTTY_SUCCESS,
                "ghostty_key_encoder_new failed"
            );
            assert_eq!(
                ghostty_key_event_new(ptr::null(), &raw mut event),
                GHOSTTY_SUCCESS,
                "ghostty_key_event_new failed"
            );
        }
        Self { encoder, event }
    }

    /// Encode a key using the terminal's current keyboard modes.
    pub fn encode(&mut self, terminal: &Terminal, input: &KeyInput, out: &mut Vec<u8>) {
        // SAFETY: Encoder, event, and terminal handles are live; option and text pointers
        // remain valid through encoding, and the event's text is cleared before return.
        unsafe {
            ghostty_key_encoder_set_from_terminal(self.encoder, terminal.raw);
            // Keys reach the encoder only when Alt should act as Meta (Option
            // keys that compose characters go through the text input path),
            // so Alt always means Alt here. `set_from_terminal` resets this.
            let option_as_alt: GhosttyOptionAsAlt = GHOSTTY_OPTION_AS_ALT_TRUE;
            ghostty_key_encoder_set(
                self.encoder,
                GHOSTTY_KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT,
                (&raw const option_as_alt).cast(),
            );
            ghostty_key_event_set_action(self.event, input.action.raw());
            ghostty_key_event_set_key(self.event, input.key.raw());
            ghostty_key_event_set_mods(self.event, input.mods.raw());
            ghostty_key_event_set_consumed_mods(self.event, 0);
            ghostty_key_event_set_composing(self.event, false);
            ghostty_key_event_set_utf8(
                self.event,
                GhosttyString {
                    ptr: input.text.as_ptr(),
                    len: input.text.len(),
                },
            );
            ghostty_key_event_set_unshifted_codepoint(
                self.event,
                input.unshifted.map_or(0, |c| c as u32),
            );
        }
        encode_into(out, |buf, len, written| {
            // SAFETY: The handles are live and encode_into supplies a writable buffer of len bytes and output length.
            unsafe { ghostty_key_encoder_encode(self.encoder, self.event, buf, len, written) }
        });
        // SAFETY: The event is live; clear its borrowed text before input can expire.
        unsafe {
            ghostty_key_event_set_utf8(self.event, GhosttyString::default());
        }
    }
}

impl Default for KeyEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for KeyEncoder {
    fn drop(&mut self) {
        // SAFETY: The event and encoder were constructed successfully and are freed exactly once.
        unsafe {
            ghostty_key_event_free(self.event);
            ghostty_key_encoder_free(self.encoder);
        }
    }
}

/// One mouse event to report to the program.
pub struct MouseInput {
    pub action: MouseAction,
    /// `None` for motion without a button.
    pub button: Option<MouseButton>,
    pub any_button_pressed: bool,
    pub mods: Mods,
    /// Surface position in device pixels.
    pub x: f32,
    pub y: f32,
}

pub struct MouseEncoder {
    encoder: GhosttyMouseEncoder,
    event: GhosttyMouseEvent,
}

/// Geometry for mapping surface pixels to cells, in device pixels.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceSize {
    pub width: u32,
    pub height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding: u32,
}

impl MouseEncoder {
    pub fn new() -> Self {
        let mut encoder = ptr::null_mut();
        let mut event = ptr::null_mut();
        // SAFETY: Constructors use the default allocator and distinct live output pointers.
        unsafe {
            assert_eq!(
                ghostty_mouse_encoder_new(ptr::null(), &raw mut encoder),
                GHOSTTY_SUCCESS,
                "ghostty_mouse_encoder_new failed"
            );
            assert_eq!(
                ghostty_mouse_event_new(ptr::null(), &raw mut event),
                GHOSTTY_SUCCESS,
                "ghostty_mouse_event_new failed"
            );
            // Only report motion when the pointer enters a new cell.
            let track_last_cell = true;
            ghostty_mouse_encoder_set(
                encoder,
                GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL,
                (&raw const track_last_cell).cast(),
            );
        }
        Self { encoder, event }
    }

    pub fn encode(
        &mut self,
        terminal: &Terminal,
        size: SurfaceSize,
        input: &MouseInput,
        out: &mut Vec<u8>,
    ) {
        let size = GhosttyMouseEncoderSize {
            size: mem::size_of::<GhosttyMouseEncoderSize>(),
            screen_width: size.width,
            screen_height: size.height,
            cell_width: size.cell_width.max(1),
            cell_height: size.cell_height.max(1),
            padding_top: size.padding,
            padding_bottom: size.padding,
            padding_right: size.padding,
            padding_left: size.padding,
        };
        // SAFETY: The handles are live and the size and bool option pointers reference live values of the documented types.
        unsafe {
            ghostty_mouse_encoder_set_from_terminal(self.encoder, terminal.raw);
            ghostty_mouse_encoder_set(
                self.encoder,
                GHOSTTY_MOUSE_ENCODER_OPT_SIZE,
                (&raw const size).cast(),
            );
            ghostty_mouse_encoder_set(
                self.encoder,
                GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED,
                (&raw const input.any_button_pressed).cast(),
            );
            ghostty_mouse_event_set_action(self.event, input.action.raw());
            match input.button {
                Some(button) => ghostty_mouse_event_set_button(self.event, button.raw()),
                None => ghostty_mouse_event_clear_button(self.event),
            };
            ghostty_mouse_event_set_mods(self.event, input.mods.raw());
            ghostty_mouse_event_set_position(
                self.event,
                GhosttyMousePosition {
                    x: input.x,
                    y: input.y,
                },
            );
        }
        encode_into(out, |buf, len, written| {
            // SAFETY: The handles are live and encode_into supplies a writable buffer of len bytes and output length.
            unsafe { ghostty_mouse_encoder_encode(self.encoder, self.event, buf, len, written) }
        });
    }
}

impl Default for MouseEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for MouseEncoder {
    fn drop(&mut self) {
        // SAFETY: The event and encoder were constructed successfully and are freed exactly once.
        unsafe {
            ghostty_mouse_event_free(self.event);
            ghostty_mouse_encoder_free(self.encoder);
        }
    }
}

/// Encode a focus gained/lost report.
pub fn encode_focus(focused: bool, out: &mut Vec<u8>) {
    let event = if focused {
        GHOSTTY_FOCUS_GAINED
    } else {
        GHOSTTY_FOCUS_LOST
    };
    encode_into(out, |buf, len, written| {
        // SAFETY: encode_into supplies a writable buffer of len bytes and an output length.
        unsafe { ghostty_focus_encode(event, buf, len, written) }
    });
}

/// Run an encoder that follows the "buf, len, out_written" convention,
/// growing the buffer if it reports `GHOSTTY_OUT_OF_SPACE`.
fn encode_into(
    out: &mut Vec<u8>,
    mut encode: impl FnMut(*mut u8, usize, *mut usize) -> GhosttyResult,
) {
    let mut buf = [0u8; 128];
    let mut written = 0usize;
    match encode(buf.as_mut_ptr(), buf.len(), &raw mut written) {
        GHOSTTY_SUCCESS => out.extend_from_slice(&buf[..written]),
        GHOSTTY_OUT_OF_SPACE => {
            let start = out.len();
            out.resize(start + written, 0);
            let mut written2 = 0usize;
            if encode(out[start..].as_mut_ptr(), written, &raw mut written2) == GHOSTTY_SUCCESS {
                out.truncate(start + written2);
            } else {
                out.truncate(start);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_ctrl(terminal: &Terminal, encoder: &mut KeyEncoder, c: char) -> Vec<u8> {
        let text = c.to_string();
        let input = KeyInput {
            action: KeyAction::Press,
            key: Key::from_us_char(c).expect("US-layout character"),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
            text: &text,
            unshifted: Some(c),
        };
        let mut out = Vec::new();
        encoder.encode(terminal, &input, &mut out);
        out
    }

    /// Each letter must reach the encoder as its own physical key. Ctrl+I
    /// and Ctrl+M would collide with Tab and Enter, so Ghostty sends them
    /// in CSI u form.
    #[test]
    fn ctrl_letters_encode_as_c0_controls() {
        let terminal = Terminal::new(80, 24);
        let mut encoder = KeyEncoder::new();
        for (c, code) in ('a'..='z').zip(1u8..) {
            let want = match c {
                'i' | 'm' => format!("\x1b[{};5u", u32::from(c)).into_bytes(),
                _ => vec![code],
            };
            assert_eq!(encode_ctrl(&terminal, &mut encoder, c), want, "ctrl+{c}");
        }
    }

    #[test]
    fn named_keys_and_mods_reach_the_encoder() {
        let terminal = Terminal::new(80, 24);
        let mut encoder = KeyEncoder::new();
        let mut out = Vec::new();
        let input = KeyInput {
            action: KeyAction::Press,
            key: Key::ArrowUp,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
            text: "",
            unshifted: None,
        };
        encoder.encode(&terminal, &input, &mut out);
        assert_eq!(out, b"\x1b[1;2A");
    }
}
