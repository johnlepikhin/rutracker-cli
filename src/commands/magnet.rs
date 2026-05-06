//! `rutracker-cli magnet` — print or copy a topic's magnet link.

use anyhow::{Context, Result};

use crate::cli::MagnetArgs;
use crate::client;
use crate::clipboard;
use crate::commands::NotFound;
use crate::config::Config;

pub async fn run(args: MagnetArgs, cfg: &Config) -> Result<()> {
    let client = client::build(cfg)?;
    let link = client
        .get_magnet_link(args.id)
        .await?
        .ok_or(NotFound("magnet link not found on topic page"))?;

    if args.copy {
        // Routes through the same multi-backend helper the TUI uses, so
        // CLI invocations also survive the X11 clipboard-manager timeout
        // that the in-process arboard path hits on bare X11.
        let backend = clipboard::copy(&link)
            .await
            .context("clipboard write failed across all backends")?;
        eprintln!("magnet copied to clipboard via {backend}");
    } else {
        println!("{link}");
    }
    Ok(())
}
