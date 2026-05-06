//! Minimal Transmission RPC client — just enough to call `torrent-add`.
//!
//! Transmission's RPC requires an `X-Transmission-Session-Id` header. The
//! daemon issues `409 Conflict` plus a fresh id on the first request; the
//! client must echo it on the retry. The id can also rotate at runtime, so
//! we allow a small bounded number of retries instead of exactly one.

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::config::TransmissionConfig;

const SESSION_HEADER: &str = "X-Transmission-Session-Id";
const MAX_SESSION_RETRIES: u8 = 3;
const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize)]
struct Request<T: Serialize> {
    method: &'static str,
    arguments: T,
}

#[derive(Deserialize)]
struct Response {
    result: String,
}

#[derive(Serialize)]
struct AddArgs<'a> {
    metainfo: &'a str,
    paused: bool,
}

/// Build a fresh HTTP client with the requested timeout. Called per
/// `add_torrent`; reqwest's `Client::build` is cheap relative to a real RPC
/// round-trip (rustls handshake costs more), so we trade ~1 ms of setup for
/// honouring whatever timeout the caller actually configured.
fn build_http(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .context("transmission RPC: failed to build HTTP client")
}

/// Send a `.torrent` file (raw bytes) to a Transmission daemon via RPC. Uses
/// `DEFAULT_HTTP_TIMEOUT` for the request-wide timeout; callers wanting a
/// different value can wrap with `tokio::time::timeout`.
pub async fn add_torrent(cfg: &TransmissionConfig, bytes: &[u8]) -> Result<()> {
    let payload = Request {
        method: "torrent-add",
        arguments: AddArgs {
            metainfo: &BASE64.encode(bytes),
            paused: false,
        },
    };
    let client = build_http(DEFAULT_HTTP_TIMEOUT)?;
    let mut session_id = String::new();

    for attempt in 0..=MAX_SESSION_RETRIES {
        let mut req = client
            .post(&cfg.url)
            .header(SESSION_HEADER, session_id.as_str())
            .json(&payload);
        if let (Some(u), Some(p)) = (&cfg.username, &cfg.password) {
            req = req.basic_auth(u, Some(p));
        }
        let resp = req
            .send()
            .await
            .context("transmission RPC request failed")?;

        if resp.status() == StatusCode::CONFLICT && attempt < MAX_SESSION_RETRIES {
            let new_id = resp
                .headers()
                .get(SESSION_HEADER)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            if new_id.is_empty() {
                return Err(anyhow!(
                    "transmission returned 409 without {SESSION_HEADER}"
                ));
            }
            if new_id == session_id {
                return Err(anyhow!(
                    "transmission returned 409 with the same session id — possible auth loop"
                ));
            }
            session_id = new_id;
            continue;
        }

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "transmission RPC failed (status {status}): {body}"
            ));
        }
        let parsed: Response = resp
            .json()
            .await
            .context("failed to parse transmission response")?;
        if parsed.result != "success" {
            return Err(anyhow!("transmission RPC error: {}", parsed.result));
        }
        return Ok(());
    }
    Err(anyhow!(
        "transmission RPC: gave up after {MAX_SESSION_RETRIES} session-id retries"
    ))
}
