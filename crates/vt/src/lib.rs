//! Safe wrapper over the parts of libghostty-vt the terminal app uses: the
//! terminal state machine, the render-state snapshot, input encoders,
//! selection and paste. Everything here is single-threaded and owned by the
//! UI thread. No libghostty handle or struct is part of this crate's public
//! API.

use core::ffi::c_void;
use core::{mem, ptr, slice, str};
use std::path::PathBuf;

use ghostty_sys::*;

/// A zeroed "sized struct" (`GHOSTTY_INIT_SIZED`) with its `size` field set.
/// Defined before the submodules so they can use it.
macro_rules! sized {
    ($ty:ty) => {{
        let mut value = <$ty>::default();
        value.size = core::mem::size_of::<$ty>();
        value
    }};
}

mod graphics;
mod input;
mod render;
mod selection;

pub use graphics::{KittyImage, KittyImageFormat, install_png_decoder};
pub use input::{
    Key, KeyAction, KeyEncoder, KeyInput, Mods, MouseAction, MouseButton, MouseEncoder, MouseInput,
    SurfaceSize, encode_focus,
};
pub use render::{CursorShape, Frame, ImageLayer, ImagePlacement, Line, RenderState, Underline};
pub use selection::GesturePoint;

/// Scrollback budget per terminal. Cells take 8 bytes, so this is about
/// 290,000 rows at 200 columns; pages are allocated as history grows.
const SCROLLBACK_MAX_BYTES: usize = 500_000_000;
/// Kitty graphics storage per screen, Ghostty's `image-storage-limit`
/// default.
const KITTY_IMAGE_STORAGE_LIMIT: u64 = 320_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl From<GhosttyColorRgb> for Rgb {
    fn from(c: GhosttyColorRgb) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

impl From<Rgb> for GhosttyColorRgb {
    fn from(c: Rgb) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

/// Pointer shapes a program can ask for (OSC 22), named after the W3C CSS
/// `cursor` values. These are pointer shapes, not text cursors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MouseShape {
    Default,
    ContextMenu,
    Help,
    Pointer,
    Progress,
    Wait,
    Cell,
    Crosshair,
    Text,
    VerticalText,
    Alias,
    Copy,
    Move,
    NoDrop,
    NotAllowed,
    Grab,
    Grabbing,
    AllScroll,
    ColResize,
    RowResize,
    NResize,
    EResize,
    SResize,
    WResize,
    NeResize,
    NwResize,
    SeResize,
    SwResize,
    EwResize,
    NsResize,
    NeswResize,
    NwseResize,
    ZoomIn,
    ZoomOut,
}

impl MouseShape {
    /// Shapes this wrapper doesn't know yet fall back to `Default`.
    fn from_raw(raw: GhosttyMouseShape) -> Self {
        match raw {
            GHOSTTY_MOUSE_SHAPE_CONTEXT_MENU => Self::ContextMenu,
            GHOSTTY_MOUSE_SHAPE_HELP => Self::Help,
            GHOSTTY_MOUSE_SHAPE_POINTER => Self::Pointer,
            GHOSTTY_MOUSE_SHAPE_PROGRESS => Self::Progress,
            GHOSTTY_MOUSE_SHAPE_WAIT => Self::Wait,
            GHOSTTY_MOUSE_SHAPE_CELL => Self::Cell,
            GHOSTTY_MOUSE_SHAPE_CROSSHAIR => Self::Crosshair,
            GHOSTTY_MOUSE_SHAPE_TEXT => Self::Text,
            GHOSTTY_MOUSE_SHAPE_VERTICAL_TEXT => Self::VerticalText,
            GHOSTTY_MOUSE_SHAPE_ALIAS => Self::Alias,
            GHOSTTY_MOUSE_SHAPE_COPY => Self::Copy,
            GHOSTTY_MOUSE_SHAPE_MOVE => Self::Move,
            GHOSTTY_MOUSE_SHAPE_NO_DROP => Self::NoDrop,
            GHOSTTY_MOUSE_SHAPE_NOT_ALLOWED => Self::NotAllowed,
            GHOSTTY_MOUSE_SHAPE_GRAB => Self::Grab,
            GHOSTTY_MOUSE_SHAPE_GRABBING => Self::Grabbing,
            GHOSTTY_MOUSE_SHAPE_ALL_SCROLL => Self::AllScroll,
            GHOSTTY_MOUSE_SHAPE_COL_RESIZE => Self::ColResize,
            GHOSTTY_MOUSE_SHAPE_ROW_RESIZE => Self::RowResize,
            GHOSTTY_MOUSE_SHAPE_N_RESIZE => Self::NResize,
            GHOSTTY_MOUSE_SHAPE_E_RESIZE => Self::EResize,
            GHOSTTY_MOUSE_SHAPE_S_RESIZE => Self::SResize,
            GHOSTTY_MOUSE_SHAPE_W_RESIZE => Self::WResize,
            GHOSTTY_MOUSE_SHAPE_NE_RESIZE => Self::NeResize,
            GHOSTTY_MOUSE_SHAPE_NW_RESIZE => Self::NwResize,
            GHOSTTY_MOUSE_SHAPE_SE_RESIZE => Self::SeResize,
            GHOSTTY_MOUSE_SHAPE_SW_RESIZE => Self::SwResize,
            GHOSTTY_MOUSE_SHAPE_EW_RESIZE => Self::EwResize,
            GHOSTTY_MOUSE_SHAPE_NS_RESIZE => Self::NsResize,
            GHOSTTY_MOUSE_SHAPE_NESW_RESIZE => Self::NeswResize,
            GHOSTTY_MOUSE_SHAPE_NWSE_RESIZE => Self::NwseResize,
            GHOSTTY_MOUSE_SHAPE_ZOOM_IN => Self::ZoomIn,
            GHOSTTY_MOUSE_SHAPE_ZOOM_OUT => Self::ZoomOut,
            _ => Self::Default,
        }
    }
}

/// Default colors: what the terminal shows until a program overrides them
/// (OSC 4/10/11/12) and returns to after a reset.
pub struct TerminalColors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub palette: [Rgb; 256],
}

/// Where the viewport sits in the scrollable area (scrollback plus active
/// screen), in rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scrollbar {
    pub total: u64,
    /// First visible row.
    pub offset: u64,
    /// Visible rows.
    pub len: u64,
}

impl Scrollbar {
    pub fn scrollable(&self) -> bool {
        self.total > self.len
    }

    /// Offset of the viewport when scrolled to the bottom.
    pub fn max_offset(&self) -> u64 {
        self.total.saturating_sub(self.len)
    }
}

/// Side effects the VT stream produced during the last write. Shared with
/// the C callbacks through the terminal's userdata pointer.
#[derive(Default)]
struct Effects {
    pty_out: Vec<u8>,
    title_changed: bool,
    size: GhosttySizeReportSize,
}

pub struct Terminal {
    raw: GhosttyTerminal,
    /// Owned via `Box::into_raw`; freed in `Drop`. Kept raw so the callbacks
    /// can mutate it while `raw` is borrowed by a C call.
    effects: *mut Effects,
    /// Mouse selection state. It pins grid rows of `raw`, so it is freed
    /// together with the terminal and never handed out.
    gesture: selection::Gesture,
}

/// What [`Terminal::paste`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    /// The text went to `take_pty_output`.
    Written,
    /// Nothing to paste (empty text).
    Empty,
    /// The text could run commands and unsafe pastes were not allowed;
    /// nothing was written.
    Unsafe,
    /// libghostty failed (out of memory, …); nothing was written.
    Failed,
}

unsafe extern "C" fn on_write_pty(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    // SAFETY: userdata is the Effects allocation registered by Terminal::new and lives through callbacks.
    let effects = unsafe { &mut *userdata.cast::<Effects>() };
    if len > 0 {
        // SAFETY: libghostty provides len readable bytes when len is nonzero.
        let bytes = unsafe { slice::from_raw_parts(data, len) };
        effects.pty_out.extend_from_slice(bytes);
    }
}

unsafe extern "C" fn on_title_changed(_terminal: GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: userdata is the live Effects allocation registered by Terminal::new.
    unsafe { (*userdata.cast::<Effects>()).title_changed = true };
}

unsafe extern "C" fn on_size(
    _terminal: GhosttyTerminal,
    userdata: *mut c_void,
    out: *mut GhosttySizeReportSize,
) -> bool {
    // SAFETY: The terminal supplies its live Effects userdata and a writable size output.
    unsafe {
        let size = (*userdata.cast::<Effects>()).size;
        if size.columns == 0 {
            return false;
        }
        *out = size;
    }
    true
}

impl Terminal {
    pub fn new(cols: u16, rows: u16) -> Self {
        let mut raw: GhosttyTerminal = ptr::null_mut();
        // SAFETY: The constructor uses the default allocator and writes to the live raw local.
        let result = unsafe { ghostty_terminal_new(ptr::null(), &raw mut raw, cols, rows) };
        assert_eq!(result, GHOSTTY_SUCCESS, "ghostty_terminal_new failed");

        let effects = Box::into_raw(Box::new(Effects::default()));
        let write_pty: unsafe extern "C" fn(GhosttyTerminal, *mut c_void, *const u8, usize) =
            on_write_pty;
        let title_changed: unsafe extern "C" fn(GhosttyTerminal, *mut c_void) = on_title_changed;
        let size: unsafe extern "C" fn(
            GhosttyTerminal,
            *mut c_void,
            *mut GhosttySizeReportSize,
        ) -> bool = on_size;
        // SAFETY: raw is live; userdata outlives it, callback signatures match their options,
        // and each other option points to the documented type for the duration of the call.
        unsafe {
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_USERDATA,
                effects.cast::<c_void>().cast_const(),
            );
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_WRITE_PTY,
                write_pty as *const c_void,
            );
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_TITLE_CHANGED,
                title_changed as *const c_void,
            );
            ghostty_terminal_set(raw, GHOSTTY_TERMINAL_OPT_SIZE, size as *const c_void);
            // libghostty's default keeps a single page of history, a few
            // hundred rows.
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
                ptr::from_ref(&SCROLLBACK_MAX_BYTES).cast(),
            );
            // ConPTY repaints its own scrollback-less screen after a resize;
            // pulling history rows back into view would make the two disagree
            // and the repaint would overwrite them.
            #[cfg(windows)]
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_RESIZE_PULL_SCROLLBACK,
                ptr::from_ref(&false).cast(),
            );
            // Grapheme clustering (mode 2027) on by default, as in Ghostty:
            // emoji sequences and modifiers occupy one cell instead of several.
            let grapheme_cluster = GhosttyTerminalModeConfig {
                mode: 2027,
                value: true,
            };
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_MODE_DEFAULT,
                (&raw const grapheme_cluster).cast(),
            );
            // Kitty graphics, configured like Ghostty: its storage limit,
            // and every transmission medium, temporary files only from the
            // temp directory programs started here inherit.
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT,
                ptr::from_ref(&KITTY_IMAGE_STORAGE_LIMIT).cast(),
            );
            for option in [
                GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_FILE,
                GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_SHARED_MEM,
            ] {
                ghostty_terminal_set(raw, option, ptr::from_ref(&true).cast());
            }
            let temp_dir = std::env::temp_dir();
            let temp_dir = temp_dir.to_string_lossy();
            let temp_dir = GhosttyString {
                ptr: temp_dir.as_ptr(),
                len: temp_dir.len(),
            };
            ghostty_terminal_set(
                raw,
                GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_MEDIUM_TEMP_FILE,
                (&raw const temp_dir).cast(),
            );
        }
        Self {
            raw,
            effects,
            gesture: selection::Gesture::new(),
        }
    }

    fn effects(&mut self) -> &mut Effects {
        // SAFETY: only reachable while no C call holding the terminal is running.
        unsafe { &mut *self.effects }
    }

    /// Feed program output through the VT parser.
    pub fn vt_write(&mut self, data: &[u8]) {
        // SAFETY: self owns the terminal and data points to data.len() readable bytes.
        unsafe { ghostty_terminal_vt_write(self.raw, data.as_ptr(), data.len()) };
    }

    /// Bytes the terminal wants to send back to the program (query replies,
    /// paste data). Drains the buffer.
    pub fn take_pty_output(&mut self) -> Vec<u8> {
        mem::take(&mut self.effects().pty_out)
    }

    /// The new title, if a title change happened since the last call.
    pub fn take_title_change(&mut self) -> Option<String> {
        if !mem::take(&mut self.effects().title_changed) {
            return None;
        }
        let mut title = GhosttyString::default();
        // SAFETY: TITLE writes a GhosttyString to a live local and self owns the terminal.
        let result = unsafe {
            ghostty_terminal_get(
                self.raw,
                GHOSTTY_TERMINAL_DATA_TITLE,
                (&raw mut title).cast(),
            )
        };
        if result != GHOSTTY_SUCCESS || title.ptr.is_null() {
            return Some(String::new());
        }
        // SAFETY: On success the non-null title is borrowed from the live terminal for title.len bytes.
        let bytes = unsafe { slice::from_raw_parts(title.ptr, title.len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    /// The working directory the shell last reported (OSC 7, OSC 9;9 or
    /// OSC 1337 CurrentDir), if any. The host of a `file://` URI is not
    /// checked: over SSH this can be a remote path.
    pub fn pwd(&self) -> Option<PathBuf> {
        let mut pwd = GhosttyString::default();
        // SAFETY: PWD writes a GhosttyString to a live local and self owns the terminal.
        let result = unsafe {
            ghostty_terminal_get(self.raw, GHOSTTY_TERMINAL_DATA_PWD, (&raw mut pwd).cast())
        };
        if result != GHOSTTY_SUCCESS || pwd.ptr.is_null() {
            return None;
        }
        // SAFETY: On success the non-null string is borrowed from the live terminal for pwd.len bytes.
        let bytes = unsafe { slice::from_raw_parts(pwd.ptr, pwd.len) };
        parse_pwd(str::from_utf8(bytes).ok()?)
    }

    pub fn set_colors(&mut self, colors: &TerminalColors) {
        let foreground = GhosttyColorRgb::from(colors.foreground);
        let background = GhosttyColorRgb::from(colors.background);
        let cursor = GhosttyColorRgb::from(colors.cursor);
        let palette = colors.palette.map(GhosttyColorRgb::from);
        let options = [
            (
                GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND,
                (&raw const foreground).cast(),
            ),
            (
                GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND,
                (&raw const background).cast(),
            ),
            (
                GHOSTTY_TERMINAL_OPT_COLOR_CURSOR,
                (&raw const cursor).cast(),
            ),
            (GHOSTTY_TERMINAL_OPT_COLOR_PALETTE, palette.as_ptr().cast()),
        ];
        for (option, value) in options {
            // SAFETY: Each option is paired with its documented RGB or palette data, alive for the call.
            unsafe { ghostty_terminal_set(self.raw, option, value) };
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_width: u32, cell_height: u32) {
        self.effects().size = GhosttySizeReportSize {
            rows,
            columns: cols,
            cell_width,
            cell_height,
        };
        // SAFETY: self owns the live terminal; size arguments are passed by value.
        unsafe { ghostty_terminal_resize(self.raw, cols, rows, cell_width, cell_height) };
    }

    /// # Safety
    /// `T` must be the output type libghostty documents for `data`.
    unsafe fn get<T: Default>(&self, data: GhosttyTerminalData) -> Option<T> {
        let mut out = T::default();
        // SAFETY: The caller guarantees the output type; self owns the terminal and out is exclusive.
        let result =
            unsafe { ghostty_terminal_get(self.raw, data, ptr::from_mut(&mut out).cast()) };
        (result == GHOSTTY_SUCCESS).then_some(out)
    }

    /// Current value of a DEC private mode (e.g. 1004 focus events).
    pub fn dec_mode(&self, mode: u16) -> bool {
        let mut config = GhosttyTerminalModeConfig {
            mode: mode & 0x7FFF,
            value: false,
        };
        // SAFETY: MODE takes a writable GhosttyTerminalModeConfig and self owns the terminal.
        let result = unsafe {
            ghostty_terminal_get(
                self.raw,
                GHOSTTY_TERMINAL_DATA_MODE,
                (&raw mut config).cast(),
            )
        };
        result == GHOSTTY_SUCCESS && config.value
    }

    pub fn mouse_tracking(&self) -> bool {
        // SAFETY: MOUSE_TRACKING outputs bool.
        unsafe { self.get::<bool>(GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING) }.unwrap_or(false)
    }

    /// The pointer shape the program asked for (OSC 22). While a program
    /// tracks the mouse without asking for one it is the arrow: Ghostty
    /// switches to it when tracking starts, libghostty leaves that to hosts.
    pub fn mouse_shape(&self) -> MouseShape {
        // SAFETY: MOUSE_SHAPE outputs GhosttyMouseShape.
        let shape = unsafe { self.get::<GhosttyMouseShape>(GHOSTTY_TERMINAL_DATA_MOUSE_SHAPE) }
            .map_or(MouseShape::Text, MouseShape::from_raw);
        if shape == MouseShape::Text && self.mouse_tracking() {
            MouseShape::Default
        } else {
            shape
        }
    }

    pub fn alternate_screen(&self) -> bool {
        // SAFETY: ACTIVE_SCREEN outputs GhosttyTerminalScreen.
        (unsafe { self.get::<GhosttyTerminalScreen>(GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN) })
            == Some(GHOSTTY_TERMINAL_SCREEN_ALTERNATE)
    }

    /// Whether the program asked for key release events (Kitty keyboard
    /// protocol with event reporting).
    pub fn reports_key_releases(&self) -> bool {
        self.kitty_keyboard_flag(GHOSTTY_KITTY_KEY_REPORT_EVENTS)
    }

    /// Whether the program asked for every key, text keys included, as
    /// escape codes (Kitty keyboard protocol).
    pub fn reports_all_keys(&self) -> bool {
        self.kitty_keyboard_flag(GHOSTTY_KITTY_KEY_REPORT_ALL)
    }

    fn kitty_keyboard_flag(&self, flag: u32) -> bool {
        // SAFETY: KITTY_KEYBOARD_FLAGS outputs uint8_t.
        let flags =
            unsafe { self.get::<u8>(GHOSTTY_TERMINAL_DATA_KITTY_KEYBOARD_FLAGS) }.unwrap_or(0);
        flags & flag as u8 != 0
    }

    /// Scroll the viewport by `delta` rows (negative = up into history).
    pub fn scroll_by(&mut self, delta: isize) {
        let scroll = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA,
            value: GhosttyTerminalScrollViewportValue { delta },
        };
        // SAFETY: self owns the live terminal and scroll's union member matches its tag.
        unsafe { ghostty_terminal_scroll_viewport(self.raw, scroll) };
    }

    /// Scroll so that scrollback row `row` (same row space as
    /// [`Scrollbar::offset`]) is the first visible row.
    pub fn scroll_to_row(&mut self, row: u64) {
        let scroll = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW,
            value: GhosttyTerminalScrollViewportValue { row: row as usize },
        };
        // SAFETY: self owns the live terminal and scroll's union member matches its tag.
        unsafe { ghostty_terminal_scroll_viewport(self.raw, scroll) };
    }

    pub fn scrollbar(&self) -> Scrollbar {
        // SAFETY: SCROLLBAR outputs GhosttyTerminalScrollbar.
        unsafe { self.get::<GhosttyTerminalScrollbar>(GHOSTTY_TERMINAL_DATA_SCROLLBAR) }.map_or(
            Scrollbar::default(),
            |bar| Scrollbar {
                total: bar.total,
                offset: bar.offset,
                len: bar.len,
            },
        )
    }

    pub fn scroll_to_bottom(&mut self) {
        let scroll = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM,
            value: GhosttyTerminalScrollViewportValue { delta: 0 },
        };
        // SAFETY: self owns the live terminal and scroll's union member matches its tag.
        unsafe { ghostty_terminal_scroll_viewport(self.raw, scroll) };
    }

    /// Grid reference for a viewport cell. Valid until the next mutating
    /// call, so it never leaves this module.
    fn viewport_ref(&self, x: u16, y: u16) -> Option<GhosttyGridRef> {
        let point = GhosttyPoint {
            tag: GHOSTTY_POINT_TAG_VIEWPORT,
            value: GhosttyPointValue {
                coordinate: GhosttyPointCoordinate { x, y: y as u32 },
            },
        };
        let mut out = GhosttyGridRef::default();
        // SAFETY: self owns the terminal, point has a viewport coordinate, and out is writable.
        let result = unsafe { ghostty_terminal_grid_ref(self.raw, point, &raw mut out) };
        (result == GHOSTTY_SUCCESS).then_some(out)
    }

    /// The OSC 8 hyperlink URI of a viewport cell, if it has one.
    pub fn hyperlink_at(&self, x: u16, y: u16) -> Option<String> {
        let grid_ref = self.viewport_ref(x, y)?;
        let mut len = 0usize;
        // SAFETY: grid_ref belongs to the unmodified terminal; a null buffer with length zero queries size.
        let result = unsafe {
            ghostty_grid_ref_hyperlink_uri(&raw const grid_ref, ptr::null_mut(), 0, &raw mut len)
        };
        if result != GHOSTTY_OUT_OF_SPACE {
            return None;
        }
        let mut uri = vec![0u8; len];
        // SAFETY: grid_ref is still valid and uri contains len writable bytes; len is a live output.
        let result = unsafe {
            ghostty_grid_ref_hyperlink_uri(&raw const grid_ref, uri.as_mut_ptr(), len, &raw mut len)
        };
        (result == GHOSTTY_SUCCESS && len > 0).then(|| {
            uri.truncate(len);
            String::from_utf8_lossy(&uri).into_owned()
        })
    }

    /// Paste text according to the terminal's modes (bracketed paste, Kitty
    /// paste events). Output goes to `take_pty_output`.
    pub fn paste(&mut self, text: &str, allow_unsafe: bool) -> PasteOutcome {
        unsafe extern "C" fn read(
            userdata: *mut c_void,
            mime: GhosttyString,
            writer: GhosttyWriter,
        ) -> bool {
            // SAFETY: paste registers a pointer to text_ref, which stays live during the synchronous callback.
            let text = unsafe { &*userdata.cast::<&str>() };
            // SAFETY: libghostty passes a valid MIME string for the duration of the callback.
            let mime = unsafe { slice::from_raw_parts(mime.ptr, mime.len) };
            if mime != b"text/plain" {
                return false;
            }
            match writer.write {
                // SAFETY: writer is supplied by libghostty; text supplies text.len() readable bytes.
                Some(write) => unsafe { write(writer.userdata, text.as_ptr(), text.len()) },
                None => false,
            }
        }

        let mime = b"text/plain";
        let mimes = [GhosttyString {
            ptr: mime.as_ptr(),
            len: mime.len(),
        }];
        let text_ref: &str = text;
        let paste = GhosttyPaste {
            size: mem::size_of::<GhosttyPaste>(),
            location: GHOSTTY_CLIPBOARD_LOCATION_STANDARD,
            source: GHOSTTY_PASTE_SOURCE_CLIPBOARD,
            mimes: mimes.as_ptr(),
            mimes_len: mimes.len(),
            reader: GhosttyMimeReader {
                read: Some(read),
                userdata: (&raw const text_ref).cast_mut().cast(),
            },
            allow_unsafe,
        };
        let mut pasted = false;
        // SAFETY: The terminal and all paste inputs remain live throughout the synchronous call; pasted is writable.
        match unsafe { ghostty_terminal_paste(self.raw, &raw const paste, &raw mut pasted) } {
            GHOSTTY_SUCCESS if pasted => PasteOutcome::Written,
            GHOSTTY_SUCCESS => PasteOutcome::Empty,
            GHOSTTY_REJECTED => PasteOutcome::Unsafe,
            _ => PasteOutcome::Failed,
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: The gesture is freed against its live terminal before that terminal and its uniquely owned Effects.
        unsafe {
            // The gesture unpins its rows from the still-live terminal.
            self.gesture.free(self.raw);
            ghostty_terminal_free(self.raw);
            drop(Box::from_raw(self.effects));
        }
    }
}

/// The path in a reported working directory: a `file://host/path` URI
/// (percent-encoded, `file:///C:/…` for Windows drives) or a bare path.
fn parse_pwd(pwd: &str) -> Option<PathBuf> {
    let Some(uri) = pwd.strip_prefix("file://") else {
        return (!pwd.is_empty()).then(|| PathBuf::from(pwd));
    };
    let path = percent_decode(&uri[uri.find('/')?..])?;
    let path = match path.strip_prefix('/') {
        Some(drive) if drive.as_bytes().get(1) == Some(&b':') => drive,
        _ => &path,
    };
    Some(PathBuf::from(path))
}

/// `%XX` escapes decoded; malformed ones stay as they are.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| u8::from_str_radix(str::from_utf8(hex).ok()?, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_query_waits_for_resize() {
        let mut terminal = Terminal::new(80, 24);
        terminal.vt_write(b"\x1b[18t");
        assert!(terminal.take_pty_output().is_empty());
        terminal.resize(80, 24, 8, 16);
        terminal.vt_write(b"\x1b[18t");
        assert_eq!(terminal.take_pty_output(), b"\x1b[8;24;80t");
    }

    #[test]
    fn pwd_accepts_file_uris_and_bare_paths() {
        let pwd = |text: &str| parse_pwd(text).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(
            pwd("file://host/tmp/a%20b/%E6%96%87"),
            Some("/tmp/a b/文".into())
        );
        assert_eq!(pwd("file:///tmp/100%"), Some("/tmp/100%".into()));
        assert_eq!(pwd("file:///C:/Users/me"), Some("C:/Users/me".into()));
        assert_eq!(pwd(r"C:\Users\me"), Some(r"C:\Users\me".into()));
        assert_eq!(pwd("file://host"), None);
        assert_eq!(pwd(""), None);
    }

    #[test]
    fn pwd_follows_osc_7() {
        let mut terminal = Terminal::new(80, 24);
        assert_eq!(terminal.pwd(), None);
        terminal.vt_write(b"\x1b]7;file://host/tmp/a%20b\x07");
        assert_eq!(terminal.pwd(), Some(PathBuf::from("/tmp/a b")));
    }

    #[test]
    fn mouse_shape_follows_tracking_and_osc_22() {
        let mut terminal = Terminal::new(80, 24);
        assert_eq!(terminal.mouse_shape(), MouseShape::Text);
        terminal.vt_write(b"\x1b[?1000h");
        assert_eq!(terminal.mouse_shape(), MouseShape::Default);
        terminal.vt_write(b"\x1b]22;pointer\x1b\\");
        assert_eq!(terminal.mouse_shape(), MouseShape::Pointer);
        terminal.vt_write(b"\x1b]22;\x1b\\\x1b[?1000l");
        assert_eq!(terminal.mouse_shape(), MouseShape::Text);
    }

    #[test]
    fn selection_drag_past_top_autoscrolls_into_history() {
        let mut terminal = Terminal::new(80, 24);
        for i in 0..100 {
            terminal.vt_write(format!("line {i}\r\n").as_bytes());
        }
        let surface = SurfaceSize {
            width: 640,
            height: 384,
            cell_width: 8,
            cell_height: 16,
            padding: 0,
        };
        let at = |row: u16, y: f32| GesturePoint {
            col: 0,
            row,
            x: 0.,
            y,
        };
        terminal.selection_press(&at(10, 168.), surface, 0);
        terminal.selection_drag(&at(5, 88.), surface, 80, false);
        assert!(!terminal.selection_autoscroll());

        let offset = terminal.scrollbar().offset;
        terminal.selection_drag(&at(0, -20.), surface, 80, false);
        assert!(terminal.selection_autoscroll());
        assert!(terminal.selection_autoscroll_tick(&at(0, -20.), surface, 80, false));
        assert_eq!(terminal.scrollbar().offset, offset - 1);

        terminal.selection_release(None);
        assert!(!terminal.selection_autoscroll());
    }

    #[test]
    fn scrollback_keeps_thousands_of_rows() {
        let mut terminal = Terminal::new(80, 24);
        for i in 0..3000 {
            terminal.vt_write(format!("line {i}\r\n").as_bytes());
        }
        // 3000 lines plus the empty row holding the cursor.
        assert_eq!(terminal.scrollbar().total, 3001);
    }
}
