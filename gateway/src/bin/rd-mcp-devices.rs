//! `rd-mcp-devices`: a terminal UI over the device store of rd-mcp, plus the non-interactive
//! subcommands `list`, `add`, `remove` and `path` (see `src/devices_tui/`).
//!
//! - No subcommand and a terminal: the TUI. Exit 0 on `q` / `Esc`; the terminal (raw mode,
//!   alternate screen) is always restored, whatever happens.
//! - The store cannot be opened: a message on stderr, exit 1, the terminal is never changed.
//! - Subcommand: nothing is drawn; a failure is a message on stderr and exit 1.

use std::io::{IsTerminal, Write};
use std::path::Path;

use clap::Parser;
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use rd_mcp::devices::Store;
use rd_mcp::devices_tui::cli::{self, Cmd, PROGRAM};
use rd_mcp::devices_tui::ui::{App, Outcome};

fn main() {
    let code = run();
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}

fn fail(msg: &str) -> i32 {
    eprintln!("{PROGRAM}: {msg}");
    1
}

fn run() -> i32 {
    let cli = cli::Cli::parse();
    let (db, key) = (cli.db_path(), cli.key_path());
    let Some(cmd) = cli.command else {
        return tui(&db, &key);
    };
    // Everything that goes to stdout is collected first, so a failed command prints nothing.
    let mut out = String::new();
    let res: Result<(), String> = match &cmd {
        Cmd::Path => {
            cli::cmd_path(&db, &key, &mut out);
            Ok(())
        }
        Cmd::List => open(&db, &key).and_then(|store| cli::cmd_list(&store, &mut out)),
        Cmd::Add(args) => open(&db, &key).and_then(|store| {
            cli::cmd_add(&store, args, &mut std::io::stdin().lock()).map(|msg| {
                out.push_str(&msg);
                out.push('\n');
            })
        }),
        Cmd::Remove { name } => open(&db, &key).and_then(|store| {
            cli::cmd_remove(&store, name).map(|msg| {
                out.push_str(&msg);
                out.push('\n');
            })
        }),
    };
    let Err(msg) = res else {
        let mut stdout = std::io::stdout().lock();
        return match stdout.write_all(out.as_bytes()).and_then(|_| stdout.flush()) {
            Ok(()) => 0,
            Err(e) => fail(&format!("cannot write to stdout: {e}")),
        };
    };
    fail(&msg)
}

fn open(db: &Path, key: &Path) -> Result<Store, String> {
    Store::open(db, key).map_err(cli::err)
}

/// The TUI. The terminal is restored when `guard` is dropped, on every path (normal exit and
/// error).
fn tui(db: &Path, key: &Path) -> i32 {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return fail("no subcommand given but stdin/stdout is not a terminal (use list, add, remove or path)");
    }
    let store = match open(db, key) {
        Ok(s) => s,
        Err(msg) => return fail(&msg),
    };
    let mut guard = match TerminalGuard::new() {
        Ok(g) => g,
        Err(msg) => return fail(&msg),
    };
    let mut app = App::new();
    // A store that cannot be listed is not fatal: the reason is shown on the first screen.
    let _ = app.load(&store);
    loop {
        let res = guard.terminal.draw(|f| rd_mcp::devices_tui::ui::view(&app, f, db));
        if let Err(e) = res {
            drop(guard);
            return fail(&format!("cannot draw the terminal UI: {e}"));
        }
        let event = match crossterm::event::read() {
            Ok(ev) => ev,
            Err(e) => {
                drop(guard);
                return fail(&format!("cannot read from the terminal: {e}"));
            }
        };
        // Only key presses act; any other event (a resize, mouse, focus) just redraws.
        let outcome = match event {
            crossterm::event::Event::Key(key) => app.handle_key(key, &store),
            _ => Outcome::Continue,
        };
        if outcome == Outcome::Quit {
            return 0; // `guard` is dropped here: raw mode off, alternate screen left.
        }
    }
}

/// Raw mode and the alternate screen, for as long as this lives.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<std::io::Stdout>>,
}

impl TerminalGuard {
    fn new() -> Result<Self, String> {
        let terminal = Terminal::new(CrosstermBackend::new(std::io::stdout())).map_err(|e| format!("cannot use the terminal: {e}"))?;
        enable_raw_mode().map_err(|e| format!("cannot switch the terminal to raw mode: {e}"))?;
        match execute!(std::io::stdout(), EnterAlternateScreen) {
            Ok(()) => Ok(TerminalGuard { terminal }),
            Err(e) => {
                // Raw mode is already on: switch it off before reporting.
                let _ = disable_raw_mode();
                Err(format!("cannot enter the alternate screen: {e}"))
            }
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        // Each step is tried even when an earlier one fails.
        let _ = disable_raw_mode();
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen);
    }
}
