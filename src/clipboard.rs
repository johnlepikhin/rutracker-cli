//! Cross-backend clipboard write. Linux clipboard plumbing is fragmented:
//! Wayland (`wl-copy`), X11 (`xclip` / `xsel`), and the in-process
//! `arboard` library all coexist with subtly different reliability
//! profiles. arboard's X11 path in particular fails when the process exits
//! before the X clipboard manager retrieves the selection (the
//! "Could not hand the clipboard contents over to the clipboard manager.
//! The request timed out." warning a user reported).
//!
//! Strategy: probe the environment, hand off to a native helper that
//! daemonises after stdin EOF (`wl-copy`, `xclip`, `xsel`), and only fall
//! back to arboard on platforms where none of those exist.

use std::process::Stdio;

use anyhow::{Context, Result};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Copy `text` into the system clipboard.
///
/// Returns the name of the backend that actually wrote the data, suitable
/// for inclusion in a UI status message ("copied via wl-copy").
///
/// # Errors
/// Returns `Err` only when **all** candidate backends fail (no Wayland,
/// no X11 helper, no arboard support). The error message includes a
/// semicolon-separated list of per-backend failures for the tracing log;
/// callers should prefer a short user-facing message that points at
/// alternative actions (e.g. `M` to open via system handler).
pub async fn copy(text: &str) -> Result<&'static str> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let x11 = std::env::var_os("DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);

    let mut errors: Vec<String> = Vec::new();

    if wayland {
        match shell_pipe("wl-copy", &[], text).await {
            Ok(()) => return Ok("wl-copy"),
            Err(e) => errors.push(format!("wl-copy: {e:#}")),
        }
    }
    if x11 {
        match shell_pipe("xclip", &["-selection", "clipboard"], text).await {
            Ok(()) => return Ok("xclip"),
            Err(e) => errors.push(format!("xclip: {e:#}")),
        }
        match shell_pipe("xsel", &["--clipboard", "--input"], text).await {
            Ok(()) => return Ok("xsel"),
            Err(e) => errors.push(format!("xsel: {e:#}")),
        }
    }

    // Final fallback. arboard is in-process so it doesn't need an external
    // helper, but on bare X11 it can still hit the clipboard-manager
    // timeout described in the module docs. We try it last so users on
    // macOS / Windows still get a working clipboard out of the box. arboard
    // requires owned data, so this is the only place we allocate.
    let text_for_arboard = text.to_owned();
    let arboard_result = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut clip = arboard::Clipboard::new().context("arboard::Clipboard::new")?;
        clip.set_text(text_for_arboard).context("arboard set_text")?;
        Ok(())
    })
    .await;

    match arboard_result {
        Ok(Ok(())) => Ok("arboard"),
        Ok(Err(e)) => {
            errors.push(format!("arboard: {e:#}"));
            Err(anyhow::anyhow!(
                "no clipboard backend worked: {}",
                errors.join("; ")
            ))
        }
        Err(join) => {
            errors.push(format!("arboard task panicked: {join}"));
            Err(anyhow::anyhow!(
                "no clipboard backend worked: {}",
                errors.join("; ")
            ))
        }
    }
}

/// Spawn `program args…`, write `text` to its stdin, then return as soon
/// as stdin is closed. We deliberately do NOT wait for the helper to
/// exit: `wl-copy` / `xclip` / `xsel` daemonise after stdin EOF so they
/// can answer subsequent paste requests, which is the whole reason
/// arboard's in-process path fails. The child becomes a zombie until the
/// kernel reaps it, which is fine for a short-lived TUI.
async fn shell_pipe(program: &str, args: &[&str], text: &str) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("spawn {program}"))?;
    let mut stdin = child
        .stdin
        .take()
        .with_context(|| format!("{program} stdin pipe missing"))?;
    stdin
        .write_all(text.as_bytes())
        .await
        .with_context(|| format!("write to {program}"))?;
    drop(stdin); // signal EOF — helper detaches and continues serving paste requests.
    Ok(())
}
