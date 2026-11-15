// Release builds on Windows are GUI apps: no console window next to the terminal.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod about;
mod app_icon;
mod box_drawing;
mod clipboard;
mod element;
mod font_picker;
mod grid;
mod i18n;
mod images;
mod keys;
mod links;
mod menu_button;
mod pty;
mod settings;
mod settings_view;
mod shell;
mod text_input;
mod theme;
mod utf16;
mod view;
mod vt;
mod workspace;

use gpui::{
    App, Bounds, KeyBinding, Menu, MenuItem, Pixels, Render, Size, TitlebarOptions,
    Window, WindowBounds, WindowOptions, actions, prelude::*, px, size,
};

use about::AboutView;
use i18n::tr;
use settings::Settings;
use settings_view::SettingsView;

use view::{
    Copy, DecreaseFontSize, IncreaseFontSize, KEY_CONTEXT, Paste, ResetFontSize, SelectAll,
};
use workspace::{ActivateLastTab, ActivateTab, CloseTab, NewTab, NextTab, PreviousTab, Workspace};

actions!(app, [About, OpenSettings, NewWindow, Quit]);

fn bind_keys(cx: &mut App) {
    text_input::bind_keys(cx);
    font_picker::bind_keys(cx);
    let ctx = Some(KEY_CONTEXT);
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-c", Copy, ctx),
            KeyBinding::new("cmd-v", Paste, ctx),
            KeyBinding::new("cmd-a", SelectAll, ctx),
            KeyBinding::new("cmd-=", IncreaseFontSize, ctx),
            KeyBinding::new("cmd-+", IncreaseFontSize, ctx),
            KeyBinding::new("cmd--", DecreaseFontSize, ctx),
            KeyBinding::new("cmd-0", ResetFontSize, ctx),
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-n", NewWindow, None),
            KeyBinding::new("cmd-t", NewTab, None),
            KeyBinding::new("cmd-w", CloseTab, None),
            KeyBinding::new("cmd-}", NextTab, None),
            KeyBinding::new("cmd-{", PreviousTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
            // 1–8 pick that tab and 9 the last one, as in browsers.
            KeyBinding::new("cmd-1", ActivateTab(0), None),
            KeyBinding::new("cmd-2", ActivateTab(1), None),
            KeyBinding::new("cmd-3", ActivateTab(2), None),
            KeyBinding::new("cmd-4", ActivateTab(3), None),
            KeyBinding::new("cmd-5", ActivateTab(4), None),
            KeyBinding::new("cmd-6", ActivateTab(5), None),
            KeyBinding::new("cmd-7", ActivateTab(6), None),
            KeyBinding::new("cmd-8", ActivateTab(7), None),
            KeyBinding::new("cmd-9", ActivateLastTab, None),
            KeyBinding::new("cmd-q", Quit, None),
        ]);
    } else {
        // Plain Ctrl+C/V belong to the shell, so clipboard shortcuts use
        // Ctrl+Shift like other Linux/Windows terminals.
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-c", Copy, ctx),
            KeyBinding::new("ctrl-shift-v", Paste, ctx),
            KeyBinding::new("shift-insert", Paste, ctx),
            KeyBinding::new("ctrl-shift-a", SelectAll, ctx),
            KeyBinding::new("ctrl-=", IncreaseFontSize, ctx),
            KeyBinding::new("ctrl-+", IncreaseFontSize, ctx),
            KeyBinding::new("ctrl--", DecreaseFontSize, ctx),
            KeyBinding::new("ctrl-0", ResetFontSize, ctx),
            KeyBinding::new("ctrl-,", OpenSettings, None),
            KeyBinding::new("ctrl-shift-n", NewWindow, None),
            KeyBinding::new("ctrl-shift-t", NewTab, None),
            KeyBinding::new("ctrl-shift-w", CloseTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
            KeyBinding::new("ctrl-pagedown", NextTab, None),
            KeyBinding::new("ctrl-pageup", PreviousTab, None),
            KeyBinding::new("ctrl-1", ActivateTab(0), None),
            KeyBinding::new("ctrl-2", ActivateTab(1), None),
            KeyBinding::new("ctrl-3", ActivateTab(2), None),
            KeyBinding::new("ctrl-4", ActivateTab(3), None),
            KeyBinding::new("ctrl-5", ActivateTab(4), None),
            KeyBinding::new("ctrl-6", ActivateTab(5), None),
            KeyBinding::new("ctrl-7", ActivateTab(6), None),
            KeyBinding::new("ctrl-8", ActivateTab(7), None),
            KeyBinding::new("ctrl-9", ActivateLastTab, None),
        ]);
    }
}

fn open_terminal_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(860.), px(540.)), cx);
    let result = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Terminal".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Workspace::new(window, cx)),
    );
    if let Err(err) = result {
        eprintln!("failed to open window: {err}");
    }
}

/// Focus the open window showing a `V`, or open one titled with message
/// `title_id`.
fn open_or_activate<V: Render>(
    cx: &mut App,
    title_id: &str,
    window_size: Size<Pixels>,
    new: fn(&mut Window, &mut gpui::Context<V>) -> V,
) {
    if let Some(handle) = cx.windows().iter().find_map(|window| window.downcast::<V>()) {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let bounds = Bounds::centered(None, window_size, cx);
    let title = tr(cx, title_id);
    let result = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.clone()),
                ..Default::default()
            }),
            is_minimizable: false,
            ..Default::default()
        },
        |window, cx| cx.new(|cx| new(window, cx)),
    );
    if let Err(err) = result {
        eprintln!("failed to open {title} window: {err}");
    }
}

fn set_menus(cx: &mut App) {
    cx.set_menus(vec![Menu::new("Terminal").items([
        MenuItem::action(tr(cx, "menu-about"), About),
        MenuItem::separator(),
        MenuItem::action(tr(cx, "menu-settings"), OpenSettings),
        MenuItem::separator(),
        MenuItem::action(tr(cx, "menu-new-window"), NewWindow),
        MenuItem::action(tr(cx, "menu-new-tab"), NewTab),
        MenuItem::action(tr(cx, "menu-close-tab"), CloseTab),
        MenuItem::separator(),
        MenuItem::action(tr(cx, "menu-quit"), Quit),
    ])]);
}

fn main() {
    vt::install_png_decoder();
    gpui_platform::application().run(|cx: &mut App| {
        // Quit when the last window closes (macOS keeps apps alive otherwise).
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        app_icon::set_app_icon();
        Settings::init(cx);
        bind_keys(cx);
        cx.on_action(|_: &About, cx| {
            open_or_activate(cx, "about-title", size(px(420.), px(260.)), AboutView::new)
        });
        cx.on_action(|_: &OpenSettings, cx| {
            open_or_activate(cx, "settings-title", size(px(720.), px(760.)), SettingsView::new)
        });
        cx.on_action(|_: &NewWindow, cx| open_terminal_window(cx));
        // Terminal windows close their tab; windows without tabs (About,
        // Settings) leave the action to this fallback and close.
        cx.on_action(|_: &CloseTab, cx| {
            if let Some(window) = cx.active_window() {
                // The window is borrowed while it dispatches the action.
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                });
            }
        });
        cx.on_action(|_: &Quit, cx| cx.quit());
        set_menus(cx);
        let mut language = i18n::current(cx);
        cx.observe_global::<Settings>(move |cx| {
            let current = i18n::current(cx);
            if current != language {
                language = current;
                set_menus(cx);
            }
        })
        .detach();

        open_terminal_window(cx);
        cx.activate(true);
    });
}
