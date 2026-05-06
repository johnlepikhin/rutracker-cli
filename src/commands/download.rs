//! `rutracker-cli download` — fetch a `.torrent` file (requires login).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use rutracker_api::{AuthenticatedClient, TopicId};

use crate::atomic;
use crate::cli::{DownloadArgs, TorrentClient};
use crate::client;
use crate::config::{Config, RunCtx};
use crate::progress::Progress;
use crate::transmission;

/// Reusable building block: download a `.torrent` and write it atomically to
/// `path`. Refuses to overwrite an existing file unless `force` is true.
/// Returns the number of bytes written. The caller owns the
/// [`AuthenticatedClient`] so multiple downloads can share one session
/// (used by the TUI).
pub async fn download_to_path(
    auth: &AuthenticatedClient,
    id: TopicId,
    path: &Path,
    force: bool,
) -> Result<usize> {
    if path.exists() && !force {
        return Err(anyhow!(
            "{} already exists; pass force=true to overwrite",
            path.display()
        ));
    }
    let bytes = auth.download_torrent(id).await?;
    atomic::write_atomic(path, &bytes)
        .with_context(|| format!("failed to write {}", path.display()))?;
    Ok(bytes.len())
}

pub async fn run(args: DownloadArgs, cfg: &Config, ctx: &RunCtx) -> Result<()> {
    let progress = Progress::from_quiet(ctx.quiet);
    let path = resolve_path(&args);

    if path.exists() && !args.force {
        return Err(anyhow!(
            "{} already exists; pass --force to overwrite",
            path.display()
        ));
    }
    progress.say("logging in...");
    let auth = client::build_authenticated(cfg).await?;
    progress.say(format!("downloading topic {}...", args.id));
    let bytes_len = download_to_path(&auth, args.id, &path, args.force).await?;
    eprintln!("downloaded {bytes_len} bytes -> {}", path.display());

    if let Some(target) = args.send {
        // The torrent has already been written to `path`; re-read it for the
        // RPC push so we don't have to round-trip via the network again.
        let bytes = std::fs::read(&path)
            .with_context(|| format!("failed to re-read {} for transmission", path.display()))?;
        send_to_client(target, &bytes, cfg, &progress).await?;
    }

    Ok(())
}

async fn send_to_client(
    target: TorrentClient,
    bytes: &[u8],
    cfg: &Config,
    progress: &Progress,
) -> Result<()> {
    match target {
        TorrentClient::Transmission => {
            let transmission_cfg = cfg
                .clients
                .transmission
                .as_ref()
                .ok_or_else(|| anyhow!(
                    "transmission not configured — add `clients.transmission.url` to your config"
                ))?;
            progress.say(format!(
                "sending to transmission at {}...",
                transmission_cfg.url
            ));
            transmission::add_torrent(transmission_cfg, bytes).await?;
            eprintln!("queued in transmission");
            Ok(())
        }
    }
}

fn resolve_path(args: &DownloadArgs) -> PathBuf {
    if let Some(explicit) = &args.output_file {
        return explicit.clone();
    }
    let filename = format!("{}.torrent", args.id.get());
    match &args.dir {
        Some(dir) => dir.join(filename),
        None => PathBuf::from(filename),
    }
}

