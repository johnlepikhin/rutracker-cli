//! `rutracker-cli status` — quick health check of the moving parts.

use std::time::Duration;

use anyhow::Result;

use crate::client;
use crate::config::Config;

pub async fn run(cfg: &Config) -> Result<()> {
    println!("rutracker-cli status");
    println!("====================");

    // 1. Config sanity.
    let cfg_path = crate::config::default_config_path();
    println!("config: {}", cfg_path.display());
    let username = cfg
        .auth
        .username
        .as_deref()
        .unwrap_or("<unset>");
    println!("user:   {username}");

    // 2. Login probe (cheap: one POST to /forum/login.php).
    print!("login:  ");
    match cfg.auth.password.as_deref() {
        None => println!("SKIP (password not configured)"),
        Some(_) => match client::build_authenticated(cfg).await {
            Ok(_) => println!("OK"),
            Err(e) => println!("FAIL ({e:#})"),
        },
    }

    // 3. api-v1 endpoint reachability — call get_tor_topic_data on a known id
    //    with a 5s timeout so a stuck DNS doesn't hang the whole status command.
    print!("api-v1: ");
    let api_check = async {
        let client = client::build(cfg)?;
        let api = client::api_v1(&client, cfg)?;
        // Probe with a stable rutracker topic id; we only care about transport,
        // not the payload content.
        api.get_tor_hash(&[rutracker_api::TopicId::new(1)])
            .await
            .map(|_| ())
            .map_err(anyhow::Error::from)
    };
    match tokio::time::timeout(Duration::from_secs(5), api_check).await {
        Err(_) => println!("FAIL (timed out after 5s)"),
        Ok(Ok(())) => println!("OK ({})", cfg.api_v1_base.as_deref().unwrap_or("default")),
        Ok(Err(e)) => println!("FAIL ({e:#})"),
    }

    // 4. Optional Transmission RPC.
    print!("transmission: ");
    match cfg.clients.transmission.as_ref() {
        None => println!("not configured"),
        Some(tcfg) => match tokio::time::timeout(
            Duration::from_secs(3),
            crate::transmission::add_torrent(tcfg, &[]),
        )
        .await
        {
            Err(_) => println!("FAIL (timed out after 3s @ {})", tcfg.url),
            // The empty-bytes call will fail at the daemon ("invalid metainfo")
            // but only AFTER the session-id handshake — which is what we want
            // to verify. A connect error means the daemon is unreachable.
            Ok(Err(e)) => {
                let s = format!("{e:#}").to_lowercase();
                if s.contains("invalid") || s.contains("metainfo") {
                    println!("OK ({})", tcfg.url);
                } else {
                    println!("FAIL ({e:#})");
                }
            }
            Ok(Ok(())) => println!("OK ({})", tcfg.url),
        },
    }

    // 5. MCP sandbox.
    print!("mcp.download_dir: ");
    match cfg.mcp.download_dir.as_ref() {
        None => println!("not configured (MCP `download` tool will refuse)"),
        Some(p) if !p.is_absolute() => println!("INVALID: {} (not absolute)", p.display()),
        Some(p) if !p.exists() => println!("MISSING: {} (create the directory)", p.display()),
        Some(p) => println!("OK ({})", p.display()),
    }

    Ok(())
}
