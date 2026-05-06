//! `rutracker-cli open <id>` — print or launch the topic URL.

use std::process::{Command, Stdio};

use anyhow::{Context, Result};

use crate::cli::OpenArgs;
use crate::config::Config;

pub fn run(args: OpenArgs, cfg: &Config) -> Result<()> {
    let url = format!(
        "{}/forum/viewtopic.php?t={}",
        cfg.base_url.trim_end_matches('/'),
        args.id.get()
    );

    if args.browser {
        launch(&url)?;
        eprintln!("opened {url}");
    } else {
        println!("{url}");
    }
    Ok(())
}

/// Launch the system URL handler (`xdg-open` on Linux, `open` on macOS,
/// `cmd /C start` on Windows) for the given URL. Used by both the `open`
/// subcommand and the TUI's `o` keybinding.
///
/// Detached spawn: child stdio is redirected to `/dev/null` and we don't
/// wait for the process to exit. Browser launchers like `xdg-open` shell
/// out to wrappers that print informational lines (e.g. "Opening in
/// existing browser session.") to stdout/stderr, which would otherwise leak
/// into a TUI's alternate screen. Detaching also lets the user keep using
/// the CLI/TUI while the browser is starting.
pub fn launch(url: &str) -> Result<()> {
    let (program, prefix_args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(target_os = "windows") {
        ("cmd", &["/C", "start", ""])
    } else {
        ("xdg-open", &[])
    };

    Command::new(program)
        .args(prefix_args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to spawn `{program}`"))?;
    Ok(())
}
