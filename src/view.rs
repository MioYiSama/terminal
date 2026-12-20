//! The terminal view: owns the libghostty terminal and the shell's pty, and
//! routes keyboard, IME, mouse and clipboard input between them.

use std::mem;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Font, KeyDownEvent, KeyUpEvent, Modifiers, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, Pixels, Point,
    PromptLevel, Render, RenderImage, ScrollDelta, ScrollEvent, SharedString, Subscription, Task,
    UTF16Selection, Window, actions, div, font, prelude::*, px, size,
};
use pty_session::{Pty, PtyEvent, PtySize, ShellKind};

use crate::clipboard::{self, Content};
use crate::element::TerminalElement;
use crate::grid::GridLayout;
use crate::i18n::tr;
use crate::images::ImageCache;
use crate::keys;
use crate::links::{self, Link};
use crate::settings::{MAX_FONT_SIZE, MIN_FONT_SIZE, Settings};
use crate::shell_command::shell_command;
use crate::theme;
use crate::utf16;
use vt::{
    Frame, ImagePlacement, KeyAction, KeyEncoder, KeyInput, MouseAction, MouseEncoder, MouseInput,
    PasteOutcome, RenderState, Scrollbar, Terminal,
};

actions!(
    terminal,
    [
        Copy,
        Paste,
        SelectAll,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
    ]
);

pub const KEY_CONTEXT: &str = "Terminal";
const MODE_FOCUS_EVENT: u16 = 1004;
const MODE_ALTERNATE_SCROLL: u16 = 1007;
/// Shortest wait between animation redraws (about 120 Hz).
const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// Most pty output applied in one update.
const MAX_OUTPUT_BATCH: usize = 1024 * 1024;
/// Time between rows scrolled while a selection drag is at the top or
/// bottom edge, as in Ghostty.
const AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(15);
/// Mouse buttons the view listens to, for presses and releases alike.
const MOUSE_BUTTONS: [MouseButton; 5] = [
    MouseButton::Left,
    MouseButton::Right,
    MouseButton::Middle,
    MouseButton::Navigate(NavigationDirection::Back),
    MouseButton::Navigate(NavigationDirection::Forward),
];

pub enum TerminalEvent {
    TitleChanged,
    /// The shell exited.
    Exited,
}

/// IME composition text, shown at the cursor until committed. Offsets the
/// platform exchanges are UTF-16 and relative to this text.
#[derive(Default)]
struct Composition {
    text: String,
    /// Caret or selection within `text`, in UTF-16 units.
    selected: Range<usize>,
}

pub struct TerminalView {
    terminal: Terminal,
    render_state: RenderState,
    frame: Frame,
    key_encoder: KeyEncoder,
    mouse_encoder: MouseEncoder,
    /// Dropped before `pty`, so the reader thread sees the UI gone and stops
    /// waiting on it while the pty closes.
    _io: Task<()>,
    pty: Option<Pty>,
    focus_handle: FocusHandle,
    font_family: String,
    font_size: Pixels,
    /// Font size from the settings; zooming changes `font_size` only.
    base_font_size: Pixels,
    layout: Option<GridLayout>,
    composition: Composition,
    /// The key press last left to the platform text input system, so the
    /// text it types can be reported as that key when the program wants
    /// every key as an escape code (Kitty keyboard protocol).
    typed_key: Option<KeyDownEvent>,
    /// Fractional scroll columns and lines carried between wheel events.
    scroll_remainder: Point<f32>,
    /// Button currently reported to the program via mouse tracking.
    reported_button: Option<vt::MouseButton>,
    selecting: bool,
    /// Scrolls the viewport while a selection drag is at the top or bottom
    /// edge.
    autoscroll: Option<Task<()>>,
    /// Modifiers last seen with keyboard or pointer input.
    modifiers: Modifiers,
    /// Scroll position as of the last frame.
    scrollbar: Scrollbar,
    /// While dragging the scrollbar thumb: the pointer's distance from the
    /// thumb's top edge.
    scrollbar_drag: Option<Pixels>,
    scrollbar_hovered: bool,
    /// Last pointer position in window coordinates.
    pointer: Option<Point<Pixels>>,
    /// Cmd (Ctrl off macOS) is held: links in the text are found too, and
    /// links open on click.
    link_modifier: bool,
    /// The cell `hovered_link` was resolved for.
    hovered_cell: Option<(u16, u16)>,
    hovered_link: Option<Link>,
    /// Title set by the program (OSC 0/2); empty if none.
    title: SharedString,
    epoch: Instant,
    image_cache: ImageCache,
    /// Redraw for the next Kitty graphics animation frame.
    animation: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TerminalView {
    /// A terminal running the shell in `cwd`, or the home directory. If
    /// `run` is given, the shell runs that file as if typed at its prompt,
    /// so its output stays on screen after it ends.
    pub fn new(
        cwd: Option<&Path>,
        run: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (cols, rows) = (80, 24);
        let mut terminal = Terminal::new(cols, rows);
        let settings = Settings::get(cx);
        let font_family = settings.font_family.clone();
        let font_size = settings.font_size();
        terminal.set_colors(&theme::terminal_colors(
            settings.flavor(window.appearance()),
        ));

        // Cell pixels are a placeholder until the first layout resizes the pty.
        let size = PtySize {
            rows,
            cols,
            pixel_width: cols * 8,
            pixel_height: rows * 16,
        };
        let (pty, events) = match Pty::spawn(&shell_command(settings.shell(), cwd), size) {
            Ok((pty, events)) => (Some(pty), Some(events)),
            Err(err) => {
                use std::error::Error as _;
                use std::fmt::Write as _;

                let mut message = format!("\x1b[31mfailed to start shell: {err}");
                let mut source = err.source();
                while let Some(cause) = source {
                    let _ = write!(message, ": {cause}");
                    source = cause.source();
                }
                message.push_str("\x1b[0m\r\n");
                terminal.vt_write(message.as_bytes());
                (None, None)
            }
        };
        if let (Some(pty), Some(run)) = (&pty, run) {
            // The pty buffers the line until the shell reads it.
            let mut line = pty.shell().quote_paths(&[run.to_path_buf()]);
            line.push('\r');
            if let Err(err) = pty.write(line.into_bytes()) {
                eprintln!("{err}");
            }
        }

        let io = match events {
            Some(mut events) => cx.spawn(async move |this, cx| {
                while let Some(event) = events.next().await {
                    let mut exited = matches!(event, PtyEvent::Exited);
                    let mut output = match event {
                        PtyEvent::Output(bytes) => bytes,
                        PtyEvent::Exited => Vec::new(),
                    };
                    // Coalesce what else is already queued into one update, up
                    // to a budget so a flood still lets frames through.
                    while !exited
                        && output.len() < MAX_OUTPUT_BATCH
                        && let Ok(event) = events.try_recv()
                    {
                        match event {
                            PtyEvent::Output(bytes) => output.extend_from_slice(&bytes),
                            PtyEvent::Exited => exited = true,
                        }
                    }
                    let updated = this.update(cx, |view, cx| {
                        if !output.is_empty() {
                            view.process_output(&output, cx);
                        }
                        if exited {
                            cx.emit(TerminalEvent::Exited);
                        }
                    });
                    if updated.is_err() || exited {
                        break;
                    }
                    yield_now().await;
                }
            }),
            None => Task::ready(()),
        };

        let focus_handle = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus_handle, window, |view, _, cx| {
                view.focus_changed(true, cx);
            }),
            cx.on_blur(&focus_handle, window, |view, _, cx| {
                view.focus_changed(false, cx);
            }),
            cx.observe_global_in::<Settings>(window, Self::apply_settings),
            cx.observe_window_appearance(window, Self::apply_theme),
        ];
        focus_handle.focus(window, cx);

        Self {
            terminal,
            render_state: RenderState::new(),
            frame: Frame::default(),
            key_encoder: KeyEncoder::new(),
            mouse_encoder: MouseEncoder::new(),
            pty,
            focus_handle,
            font_family,
            font_size,
            base_font_size: font_size,
            layout: None,
            composition: Composition::default(),
            typed_key: None,
            scroll_remainder: Point::default(),
            reported_button: None,
            selecting: false,
            autoscroll: None,
            modifiers: Modifiers::default(),
            scrollbar: Scrollbar::default(),
            scrollbar_drag: None,
            scrollbar_hovered: false,
            pointer: None,
            link_modifier: false,
            hovered_cell: None,
            hovered_link: None,
            title: SharedString::default(),
            epoch: Instant::now(),
            image_cache: ImageCache::default(),
            animation: None,
            _subscriptions: subscriptions,
            _io: io,
        }
    }

    pub fn font(&self) -> Font {
        font(self.font_family.clone())
    }

    pub fn font_size(&self) -> Pixels {
        self.font_size
    }

    pub fn marked_text(&self) -> &str {
        &self.composition.text
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Title set by the program, or empty.
    pub fn title(&self) -> &SharedString {
        &self.title
    }

    /// The working directory here: the foreground program's, else the one
    /// the shell last reported (the only source on Windows).
    pub fn cwd(&self) -> Option<PathBuf> {
        self.pty
            .as_ref()
            .and_then(Pty::foreground_cwd)
            .or_else(|| self.terminal.pwd())
    }

    /// The scrollbar thumb's slot as of the last frame, and whether it is
    /// highlighted (hovered or dragged).
    pub fn scrollbar_thumb(&self) -> Option<(Bounds<Pixels>, bool)> {
        let thumb = self.layout?.scrollbar_thumb(self.scrollbar)?;
        Some((
            thumb,
            self.scrollbar_hovered || self.scrollbar_drag.is_some(),
        ))
    }

    /// Apply the grid size the element computed, resizing the terminal and
    /// the pty when the cell grid changes.
    pub fn set_layout(&mut self, layout: GridLayout) {
        let resized = self.layout.is_none_or(|old| old.grid_changed(&layout));
        self.layout = Some(layout);
        if !resized {
            return;
        }
        let cell_width = layout.device(layout.cell_width);
        let cell_height = layout.device(layout.line_height);
        self.terminal
            .resize(layout.cols, layout.rows, cell_width, cell_height);
        if let Some(pty) = &self.pty {
            pty.resize(layout.pty_size());
        }
        self.flush_replies();
    }

    /// Refresh the frame to draw, advancing image animations first.
    pub fn snapshot(&mut self, cx: &mut Context<Self>) -> &Frame {
        self.tick_animations(cx);
        self.render_state.snapshot(&self.terminal, &mut self.frame);
        self.scrollbar = self.terminal.scrollbar();
        // Output may have moved or replaced the link under the pointer.
        self.hovered_cell = self.pointer_cell();
        self.hovered_link = self.link_at(self.hovered_cell);
        &self.frame
    }

    /// The link to underline and preview, as of the last frame.
    pub fn hovered_link(&self) -> Option<&Link> {
        self.hovered_link.as_ref()
    }

    /// Whether a click would open the hovered link.
    pub fn link_clickable(&self) -> bool {
        self.link_modifier
    }

    fn pointer_cell(&self) -> Option<(u16, u16)> {
        self.layout?.cell_containing(self.pointer?)
    }

    /// OSC 8 hyperlinks are shown on hover; URLs and paths in the text only
    /// while the link modifier is held, since finding them is a guess.
    fn link_at(&self, cell: Option<(u16, u16)>) -> Option<Link> {
        let (col, row) = cell?;
        let text_links = self.link_modifier.then_some(|| self.cwd());
        links::link_at(&self.terminal, &self.frame, col, row, text_links)
    }

    /// The pointer left the window.
    pub fn mouse_exit(&mut self, cx: &mut Context<Self>) {
        self.pointer = None;
        self.update_hovered_link(false, cx);
    }

    /// Resolve the hovered link again if the pointer is over another cell
    /// than last time, or if `force`d because what links are shown changed.
    fn update_hovered_link(&mut self, force: bool, cx: &mut Context<Self>) {
        let cell = self.pointer_cell();
        if !force && cell == self.hovered_cell {
            return;
        }
        self.hovered_cell = cell;
        let link = self.link_at(cell);
        if link != self.hovered_link {
            self.hovered_link = link;
            cx.notify();
        }
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_modifiers(event.modifiers, cx);
    }

    /// Track held modifiers, which pick the pointer shape and whether links
    /// are found in the text.
    fn set_modifiers(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        let style = self.pointer_style();
        self.modifiers = modifiers;
        if self.pointer_style() != style {
            cx.notify();
        }
        self.set_link_modifier(modifiers.secondary(cx), cx);
    }

    /// The pointer over the terminal, like Ghostty's: an I-beam while
    /// Shift selects over a program that tracks the mouse, a crosshair while
    /// Alt would select a rectangle, else the shape the program asked for.
    fn pointer_style(&self) -> CursorStyle {
        let m = &self.modifiers;
        if m.shift || !self.terminal.mouse_tracking() {
            if m.alt {
                return CursorStyle::Crosshair;
            }
            if m.shift {
                return CursorStyle::IBeam;
            }
        }
        keys::cursor_style(self.terminal.mouse_shape())
    }

    fn set_link_modifier(&mut self, held: bool, cx: &mut Context<Self>) {
        let changed = held != self.link_modifier;
        if changed {
            self.link_modifier = held;
            // A hovered link's cursor changes even when the link stays.
            if self.hovered_link.is_some() {
                cx.notify();
            }
        }
        self.update_hovered_link(changed, cx);
    }

    /// The last snapshot's images with their textures.
    pub fn images(&mut self, window: &mut Window) -> Vec<(ImagePlacement, Arc<RenderImage>)> {
        self.image_cache
            .update(&self.terminal, &self.frame.images, window)
    }

    /// Show the animation frames due now and schedule a redraw for the next
    /// one. Programs start animations by writing, which redraws anyway.
    fn tick_animations(&mut self, cx: &mut Context<Self>) {
        let now = self.epoch.elapsed().as_millis() as u64;
        self.animation = self.terminal.tick_animations(now).map(|next| {
            let delay = Duration::from_millis(next.saturating_sub(now)).max(MIN_FRAME_INTERVAL);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }

    fn apply_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = Settings::get(cx);
        if self.font_family != settings.font_family {
            self.font_family = settings.font_family.clone();
        }
        if self.base_font_size != settings.font_size() {
            self.base_font_size = settings.font_size();
            self.font_size = self.base_font_size;
        }
        self.apply_theme(window, cx);
    }

    fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let flavor = Settings::get(cx).flavor(window.appearance());
        self.terminal.set_colors(&theme::terminal_colors(flavor));
        cx.notify();
    }

    fn process_output(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.terminal.vt_write(bytes);
        self.flush_replies();
        if let Some(title) = self.terminal.take_title_change() {
            self.title = title.into();
            cx.emit(TerminalEvent::TitleChanged);
        }
        cx.notify();
    }

    fn write_to_pty(&self, bytes: Vec<u8>) {
        if let Some(pty) = &self.pty
            && let Err(err) = pty.write(bytes)
        {
            eprintln!("{err}");
        }
    }

    /// Forward replies the terminal generated (device status, paste data, …).
    fn flush_replies(&mut self) {
        let replies = self.terminal.take_pty_output();
        self.write_to_pty(replies);
    }

    /// Send user-typed bytes: like other terminals, typing returns the
    /// viewport to the bottom and clears the selection.
    fn send_user_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        self.terminal.scroll_to_bottom();
        self.terminal.clear_selection();
        self.write_to_pty(bytes);
        cx.notify();
    }

    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.terminal.dec_mode(MODE_FOCUS_EVENT) {
            let mut out = Vec::new();
            vt::encode_focus(focused, &mut out);
            self.write_to_pty(out);
        }
        cx.notify();
    }

    // ---- keyboard ---------------------------------------------------------

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.typed_key = None;
        // While the IME is composing, it owns every key.
        if !self.composition.text.is_empty() {
            return;
        }
        // Ctrl+V pastes copied files and images as paths. Otherwise it stays
        // a key for the program (^V: literal next in shells, block selection
        // in Vim), which may read an image from the clipboard itself.
        let m = &event.keystroke.modifiers;
        if event.keystroke.key == "v"
            && m.control
            && !(m.shift || m.alt || m.platform || m.function)
            && let Some(content @ (Content::Paths(_) | Content::Image(_))) = clipboard::read(cx)
        {
            cx.stop_propagation();
            self.paste_content(content, window, cx);
            return;
        }
        if let Some(bytes) = keys::word_move(&event.keystroke) {
            cx.stop_propagation();
            self.send_user_input(bytes.to_vec(), cx);
            return;
        }
        let mut text = String::new();
        let Some(mut input) = keys::encodable(&event.keystroke, &mut text) else {
            // The text input system types it, or composes with it.
            self.typed_key = Some(event.clone());
            return;
        };
        if event.is_held {
            input.action = KeyAction::Repeat;
        }
        let mut out = Vec::new();
        self.key_encoder.encode(&self.terminal, &input, &mut out);
        cx.stop_propagation();
        self.send_user_input(out, cx);
    }

    fn key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.typed_key = None;
        // Releases only matter to programs using the Kitty keyboard protocol
        // with event reporting.
        if !self.terminal.reports_key_releases() || keys::word_move(&event.keystroke).is_some() {
            return;
        }
        let mut text = String::new();
        let keystroke = &event.keystroke;
        let input = match keys::encodable(keystroke, &mut text) {
            Some(input) => input,
            // Text keys are reported too if the program wants every key.
            None if self.terminal.reports_all_keys()
                && self.composition.text.is_empty()
                && !keystroke.modifiers.platform =>
            {
                keys::text_key(keystroke, "")
            }
            None => return,
        };
        let input = KeyInput {
            action: KeyAction::Release,
            ..input
        };
        let mut out = Vec::new();
        self.key_encoder.encode(&self.terminal, &input, &mut out);
        cx.stop_propagation();
        self.write_to_pty(out);
    }

    // ---- actions ----------------------------------------------------------

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self
            .terminal
            .selection_text()
            .filter(|text| !text.is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(content) = clipboard::read(cx) {
            self.paste_content(content, window, cx);
        }
    }

    /// Quoting rules for pasted paths: the shell's, or POSIX without one.
    fn shell(&self) -> ShellKind {
        self.pty.as_ref().map_or(ShellKind::Posix, Pty::shell)
    }

    fn paste_content(&mut self, content: Content, window: &mut Window, cx: &mut Context<Self>) {
        let image = match content {
            Content::Text(text) => return self.paste_or_confirm(text, window, cx),
            Content::Paths(paths) => {
                let text = self.shell().quote_paths(&paths);
                return self.paste_or_confirm(text, window, cx);
            }
            Content::Image(image) => image,
        };
        // Saving may mean converting a large TIFF: keep it off the UI thread.
        let saved = cx
            .background_executor()
            .spawn(async move { clipboard::save_image(&image) });
        cx.spawn_in(window, async move |this, cx| match saved.await {
            Ok(path) => {
                let _ = this.update_in(cx, |view, window, cx| {
                    let text = view.shell().quote_paths(&[path]);
                    view.paste_or_confirm(text, window, cx);
                });
            }
            Err(err) => eprintln!("failed to save the clipboard image: {err}"),
        })
        .detach();
    }

    fn paste_or_confirm(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.paste_text(&text, false, cx) != PasteOutcome::Unsafe {
            return;
        }
        // The text could run commands on its own (e.g. contains a newline
        // outside bracketed paste): ask first.
        let [title, detail, confirm, cancel] = [
            "paste-unsafe-title",
            "paste-unsafe-detail",
            "paste-unsafe-confirm",
            "paste-unsafe-cancel",
        ]
        .map(|id| tr(cx, id));
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &[confirm.as_ref(), cancel.as_ref()],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |view, cx| view.paste_text(&text, true, cx));
            }
        })
        .detach();
    }

    fn paste_text(
        &mut self,
        text: &str,
        allow_unsafe: bool,
        cx: &mut Context<Self>,
    ) -> PasteOutcome {
        let outcome = self.terminal.paste(text, allow_unsafe);
        match outcome {
            PasteOutcome::Written => {
                let out = self.terminal.take_pty_output();
                self.send_user_input(out, cx);
            }
            PasteOutcome::Failed => eprintln!("failed to paste {} bytes", text.len()),
            PasteOutcome::Empty | PasteOutcome::Unsafe => {}
        }
        outcome
    }

    fn select_all(&mut self, _: &SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        self.terminal.select_all();
        cx.notify();
    }

    fn change_font_size(&mut self, size: Pixels, cx: &mut Context<Self>) {
        self.font_size = size.clamp(px(MIN_FONT_SIZE), px(MAX_FONT_SIZE));
        cx.notify();
    }

    // ---- mouse ------------------------------------------------------------

    /// Whether mouse events go to the program instead of driving selection.
    /// Holding Shift always selects, as in other terminals.
    fn reports_mouse(&self, shift: bool) -> bool {
        !shift && self.terminal.mouse_tracking()
    }

    fn report_mouse(
        &mut self,
        action: MouseAction,
        button: Option<vt::MouseButton>,
        position: Point<Pixels>,
        modifiers: &gpui::Modifiers,
    ) {
        let Some(layout) = self.layout else { return };
        let (x, y) = layout.surface_position(position);
        let input = MouseInput {
            action,
            button,
            any_button_pressed: self.reported_button.is_some(),
            mods: keys::mods(modifiers),
            x,
            y,
        };
        let mut out = Vec::new();
        self.mouse_encoder
            .encode(&self.terminal, layout.surface_size(), &input, &mut out);
        self.write_to_pty(out);
    }

    /// Start a thumb drag if the press hit the scrollbar. Pressing the track
    /// outside the thumb jumps there and keeps dragging from the thumb's
    /// center.
    fn scrollbar_press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(layout) = self.layout else {
            return false;
        };
        let Some(thumb) = layout.scrollbar_thumb(self.scrollbar) else {
            return false;
        };
        if event.button != MouseButton::Left || !layout.scrollbar_track().contains(&event.position)
        {
            return false;
        }
        let grab = if thumb.contains(&event.position) {
            event.position.y - thumb.top()
        } else {
            let grab = thumb.size.height / 2.;
            let offset = layout.scrollbar_offset_at(self.scrollbar, event.position.y - grab);
            self.terminal.scroll_to_row(offset);
            grab
        };
        self.scrollbar_drag = Some(grab);
        cx.notify();
        true
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        if self.scrollbar_press(event, cx) {
            return;
        }
        // Cmd+click (Ctrl+click off macOS) opens a link, even over programs
        // that use the mouse.
        if event.button == MouseButton::Left && event.modifiers.secondary(cx) {
            self.pointer = Some(event.position);
            self.link_modifier = true;
            if let Some(link) = self.link_at(self.pointer_cell()) {
                cx.open_url(&link.url);
                return;
            }
        }
        if self.reports_mouse(event.modifiers.shift) {
            let button = keys::mouse_button(event.button);
            self.reported_button = Some(button);
            self.report_mouse(
                MouseAction::Press,
                Some(button),
                event.position,
                &event.modifiers,
            );
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let Some(layout) = self.layout else { return };
        let now = self.epoch.elapsed().as_nanos() as u64;
        let point = layout.gesture_point(event.position);
        self.terminal
            .selection_press(&point, layout.surface_size(), now);
        self.selecting = true;
        cx.notify();
    }

    /// Registered window-wide by the element so drags keep working when the
    /// pointer leaves the terminal.
    pub fn mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.layout else { return };
        self.pointer = Some(event.position);
        self.set_modifiers(event.modifiers, cx);
        if let Some(grab) = self.scrollbar_drag {
            let offset = layout.scrollbar_offset_at(self.scrollbar, event.position.y - grab);
            self.terminal.scroll_to_row(offset);
            cx.notify();
            return;
        }
        let hovered =
            self.scrollbar.scrollable() && layout.scrollbar_track().contains(&event.position);
        if hovered != self.scrollbar_hovered {
            self.scrollbar_hovered = hovered;
            cx.notify();
        }
        if self.reports_mouse(event.modifiers.shift) {
            if layout.bounds.contains(&event.position) || self.reported_button.is_some() {
                self.report_mouse(
                    MouseAction::Motion,
                    self.reported_button,
                    event.position,
                    &event.modifiers,
                );
            }
            return;
        }
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        // Alt-drag selects a rectangle, like Ghostty.
        let rectangle = event.modifiers.alt;
        let point = layout.gesture_point(event.position);
        if self
            .terminal
            .selection_drag(&point, layout.surface_size(), layout.cols, rectangle)
        {
            cx.notify();
        }
        self.update_autoscroll(cx);
    }

    /// Start or stop scrolling the viewport as the selection drag reaches
    /// or leaves the top or bottom edge.
    fn update_autoscroll(&mut self, cx: &mut Context<Self>) {
        if !self.terminal.selection_autoscroll() {
            self.autoscroll = None;
            return;
        }
        if self.autoscroll.is_some() {
            return;
        }
        self.autoscroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
                let scrolling = this.update(cx, |view, cx| view.autoscroll_tick(cx));
                if !scrolling.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// Scroll one row and extend the selection to the pointer. Returns
    /// whether to keep going.
    fn autoscroll_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let scrolling = match (self.layout, self.pointer) {
            (Some(layout), Some(pointer)) if self.selecting => {
                let point = layout.gesture_point(pointer);
                self.terminal.selection_autoscroll_tick(
                    &point,
                    layout.surface_size(),
                    layout.cols,
                    self.modifiers.alt,
                );
                // The viewport moved even if the selection did not.
                cx.notify();
                self.terminal.selection_autoscroll()
            }
            _ => false,
        };
        if !scrolling {
            self.autoscroll = None;
        }
        scrolling
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && self.scrollbar_drag.take().is_some() {
            cx.notify();
            return;
        }
        let button = keys::mouse_button(event.button);
        if self.reported_button == Some(button) {
            self.reported_button = None;
            self.report_mouse(
                MouseAction::Release,
                Some(button),
                event.position,
                &event.modifiers,
            );
            return;
        }
        if self.selecting && event.button == MouseButton::Left {
            self.selecting = false;
            self.autoscroll = None;
            let point = self
                .layout
                .map(|layout| layout.gesture_point(event.position));
            self.terminal.selection_release(point.as_ref());
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else { return };
        let (columns, lines) = match event.delta {
            ScrollDelta::Pixels(delta) => (
                f32::from(delta.x) / f32::from(layout.cell_width),
                f32::from(delta.y) / f32::from(layout.line_height),
            ),
            ScrollDelta::Lines(delta) => (delta.x, delta.y),
        };
        // Positive deltas scroll toward older content (wheel up) and left.
        let columns = whole_steps(&mut self.scroll_remainder.x, columns);
        let lines = whole_steps(&mut self.scroll_remainder.y, lines);

        if self.reports_mouse(event.modifiers.shift) {
            let wheel = [
                (lines, vt::MouseButton::Four, vt::MouseButton::Five),
                (columns, vt::MouseButton::Six, vt::MouseButton::Seven),
            ];
            for (steps, positive, negative) in wheel {
                let button = if steps > 0 { positive } else { negative };
                for _ in 0..steps.unsigned_abs() {
                    self.report_mouse(
                        MouseAction::Press,
                        Some(button),
                        event.position,
                        &event.modifiers,
                    );
                }
            }
            return;
        }
        // Without mouse reporting there is nothing to scroll sideways.
        if lines == 0 {
            return;
        }
        let count = lines.unsigned_abs() as usize;
        let up = lines > 0;
        if self.terminal.alternate_screen() && self.terminal.dec_mode(MODE_ALTERNATE_SCROLL) {
            // Full-screen programs without mouse support (less, man) get
            // arrow keys instead.
            let input = keys::arrow(up);
            let mut out = Vec::new();
            for _ in 0..count {
                self.key_encoder.encode(&self.terminal, &input, &mut out);
            }
            self.write_to_pty(out);
        } else {
            let rows = count as isize;
            self.terminal.scroll_by(if up { -rows } else { rows });
            cx.notify();
        }
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = &self.composition.text;
        let start = utf16::to_byte(text, range.start);
        let end = utf16::to_byte(text, range.end);
        adjusted_range.replace(utf16::from_byte(text, start)..utf16::from_byte(text, end));
        Some(text[start..end].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.composition.selected.clone(),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let text = &self.composition.text;
        (!text.is_empty()).then(|| 0..utf16::len(text))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.composition = Composition::default();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Committed text goes to the program verbatim, unless it is what a
        // single key typed and the program wants every key as an escape code.
        // IME results are always text.
        let typed_key = self.typed_key.take();
        let composed = !mem::take(&mut self.composition).text.is_empty();
        let bytes = match typed_key {
            Some(event)
                if !composed
                    && event.keystroke.key_char.as_deref() == Some(text)
                    && self.terminal.reports_all_keys() =>
            {
                let mut input = keys::text_key(&event.keystroke, text);
                if event.is_held {
                    input.action = KeyAction::Repeat;
                }
                let mut out = Vec::new();
                self.key_encoder.encode(&self.terminal, &input, &mut out);
                out
            }
            _ => text.as_bytes().to_vec(),
        };
        self.send_user_input(bytes, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The key started or continued a composition; it typed nothing itself.
        self.typed_key = None;
        // Without a range the whole composition is replaced.
        let composition = &mut self.composition;
        let replaced = match range {
            Some(range) => {
                utf16::to_byte(&composition.text, range.start)
                    ..utf16::to_byte(&composition.text, range.end)
            }
            None => 0..composition.text.len(),
        };
        composition.text.replace_range(replaced.clone(), new_text);
        // The new selection is relative to the inserted text.
        let start = utf16::from_byte(&composition.text, replaced.start);
        composition.selected = match new_selected_range {
            Some(selected) => start + selected.start..start + selected.end,
            None => {
                let end = start + utf16::len(new_text);
                end..end
            }
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Anchor the IME candidate window at the cursor cell.
        let layout = self.layout?;
        let cursor = self.frame.cursor?;
        let origin = layout.cell_origin(cursor.x as f32 + range.start as f32, cursor.y as f32);
        Some(Bounds::new(
            origin,
            size(layout.cell_width, layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .id("terminal")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .cursor(self.pointer_style())
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(|view, _: &IncreaseFontSize, _, cx| {
                view.change_font_size(view.font_size + px(1.), cx);
            }))
            .on_action(cx.listener(|view, _: &DecreaseFontSize, _, cx| {
                view.change_font_size(view.font_size - px(1.), cx);
            }))
            .on_action(cx.listener(|view, _: &ResetFontSize, _, cx| {
                view.change_font_size(view.base_font_size, cx);
            }))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_scroll(cx.listener(Self::scroll));
        // Releases outside the terminal end drags and reported presses too.
        for button in MOUSE_BUTTONS {
            root = root
                .on_mouse_down(button, cx.listener(Self::mouse_down))
                .on_mouse_up(button, cx.listener(Self::mouse_up))
                .on_mouse_up_out(button, cx.listener(Self::mouse_up));
        }
        root.child(TerminalElement::new(cx.entity()))
    }
}

/// Add `delta` to the fractional `remainder` and take out its whole steps.
fn whole_steps(remainder: &mut f32, delta: f32) -> i32 {
    *remainder += delta;
    let steps = remainder.trunc();
    *remainder -= steps;
    steps as i32
}

/// Go to the back of the executor's queue once, so pending frames and input
/// run before the task continues.
async fn yield_now() {
    let mut yielded = false;
    futures::future::poll_fn(|cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}

/// GPUI's element input handler with macOS press-and-hold disabled, so a held
/// key repeats as in other terminals instead of opening the accent picker.
pub struct TerminalInputHandler(gpui::ElementInputHandler<TerminalView>);

impl TerminalInputHandler {
    pub fn new(bounds: Bounds<Pixels>, view: gpui::Entity<TerminalView>) -> Self {
        Self(gpui::ElementInputHandler::new(bounds, view))
    }
}

impl gpui::InputHandler for TerminalInputHandler {
    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.0
            .selected_text_range(ignore_disabled_input, window, cx)
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.0.marked_text_range(window, cx)
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.0
            .text_for_range(range_utf16, adjusted_range, window, cx)
    }

    fn replace_text_in_range(
        &mut self,
        replacement_range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0
            .replace_text_in_range(replacement_range, text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.replace_and_mark_text_in_range(
            range_utf16,
            new_text,
            new_selected_range,
            window,
            cx,
        );
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        self.0.unmark_text(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.0.bounds_for_range(range_utf16, window, cx)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.0.character_index_for_point(point, window, cx)
    }

    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}
