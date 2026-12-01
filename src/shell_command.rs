//! The command a terminal runs: the configured program or the user's shell,
//! with an environment that describes this terminal.

use std::path::Path;

use pty_session::Command;

/// Whether the inherited variable `name` describes the terminal or multiplexer
/// this app was launched from, e.g. a terminal pane in an editor. Programs
/// detect their terminal from these before `TERM_PROGRAM`, so passed on they
/// would mistake this terminal for that one.
fn describes_another_terminal(name: &str) -> bool {
    const PREFIXES: [&str; 10] = [
        "ALACRITTY_",
        "GHOSTTY_",
        "ITERM_",
        "KITTY_",
        "KONSOLE_",
        "VSCODE_",
        "WEZTERM_",
        "WT_",
        "ZED_",
        "ZELLIJ",
    ];
    const NAMES: [&str; 11] = [
        "COLORFGBG",
        "LC_TERMINAL",
        "LC_TERMINAL_VERSION",
        "STY",
        "TERMINAL_EMULATOR",
        "TERM_FEATURES",
        "TERM_PROGRAM_VERSION",
        "TERM_SESSION_ID",
        "TMUX",
        "TMUX_PANE",
        "VTE_VERSION",
    ];
    PREFIXES.iter().any(|prefix| name.starts_with(prefix)) || NAMES.contains(&name)
}

/// Run `program`, or the user's default shell if `None`, in `cwd` if it is a
/// directory, else in the home directory.
pub fn shell_command(program: Option<&str>, cwd: Option<&Path>) -> Command {
    let mut cmd = program.map_or_else(Command::default_shell, Command::new);
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(describes_another_terminal) {
            cmd.env_remove(name);
        }
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    // The terminal is libghostty, so programs that pick features by
    // terminal (Kitty graphics with Unicode placeholders, OSC 8, …) get
    // them by recognizing Ghostty; without a known name they assume an
    // xterm with none of them.
    cmd.env("TERM_PROGRAM", "ghostty");
    // PowerShell 7.6.6/7.6.7 crash on startup (in Windows Terminal too)
    // while printing the "new version available" banner under non-English
    // UI cultures such as zh-Hans and ja-JP: the localized message yields
    // a negative `PadRight` width (PowerShell/PowerShell#28131). Skip the
    // update check unless the user configured it.
    if cfg!(windows) && std::env::var_os("POWERSHELL_UPDATECHECK").is_none() {
        cmd.env("POWERSHELL_UPDATECHECK", "Off");
    }
    let cwd = cwd
        .filter(|dir| dir.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| dirs::home_dir().filter(|home| home.is_dir()));
    if let Some(cwd) = cwd {
        cmd.cwd(cwd);
    }
    cmd
}
