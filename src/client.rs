//! Build the rutracker-api client from the resolved configuration.

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use rutracker_api::{ApiV1, AuthenticatedClient, Client};

use crate::config::Config;

/// Hard upper bound on per-request timeout. Stops a misconfigured
/// `timeout_secs: 3600` from making the CLI hang indefinitely on a stuck
/// connection.
const MAX_TIMEOUT_SECS: u64 = 120;
/// Hard upper bound on connect timeout.
const MAX_CONNECT_TIMEOUT_SECS: u64 = 30;

/// Build an anonymous client.
pub fn build(cfg: &Config) -> Result<Client> {
    let timeout = cfg.timeout_secs.min(MAX_TIMEOUT_SECS);
    let connect_timeout = cfg.connect_timeout_secs.min(MAX_CONNECT_TIMEOUT_SECS);
    let mut builder = Client::builder()
        .base_url(cfg.base_url.clone())
        .user_agent(cfg.user_agent.clone())
        .timeout(Duration::from_secs(timeout))
        .connect_timeout(Duration::from_secs(connect_timeout));

    if let Some(proxy) = cfg.proxy.as_deref() {
        builder = builder
            .proxy(proxy)
            .with_context(|| format!("invalid proxy URL: {proxy}"))?;
    }

    builder.build().context("failed to build rutracker client")
}

/// Construct an `ApiV1` handle, applying the optional `api_v1_base` override
/// from `cfg`. The library's hard-coded default (`api.t-ru.org`) no longer
/// resolves, so we always carry a working override.
pub fn api_v1<'a>(client: &'a Client, cfg: &Config) -> Result<ApiV1<'a>> {
    let api = client.api_v1();
    if let Some(base) = cfg.api_v1_base.as_deref() {
        api.with_base(base)
            .with_context(|| format!("invalid api_v1_base URL: {base}"))
    } else {
        Ok(api)
    }
}

/// Compute the per-request timeout that [`build`] would actually use after
/// clamping. Exposed for tests; the production path simply calls `build`.
#[cfg(test)]
pub(crate) fn effective_timeout_secs(cfg: &Config) -> u64 {
    cfg.timeout_secs.min(MAX_TIMEOUT_SECS)
}

#[cfg(test)]
pub(crate) fn effective_connect_timeout_secs(cfg: &Config) -> u64 {
    cfg.connect_timeout_secs.min(MAX_CONNECT_TIMEOUT_SECS)
}

/// Build an anonymous client and immediately log in. Reads credentials from
/// `cfg.auth`; returns an error if either field is missing.
pub async fn build_authenticated(cfg: &Config) -> Result<AuthenticatedClient> {
    let username = cfg
        .auth
        .username
        .as_deref()
        .ok_or_else(|| anyhow!("rutracker username not set (config.auth.username or RUTRACKER_USER)"))?;
    let password = cfg
        .auth
        .password
        .as_deref()
        .ok_or_else(|| anyhow!("rutracker password not set (config.auth.password or RUTRACKER_PASS)"))?;

    let client = build(cfg)?;
    let auth = client
        .login(username, password)
        .await
        .context("rutracker login failed")?;
    Ok(auth)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with_timeout(timeout_secs: u64) -> Config {
        Config {
            timeout_secs,
            ..Config::default()
        }
    }

    fn cfg_with_connect(connect_timeout_secs: u64) -> Config {
        Config {
            connect_timeout_secs,
            ..Config::default()
        }
    }

    #[test]
    fn timeout_clamped_to_ceiling() {
        assert_eq!(effective_timeout_secs(&cfg_with_timeout(9999)), MAX_TIMEOUT_SECS);
    }

    #[test]
    fn timeout_passed_through_when_under_ceiling() {
        assert_eq!(effective_timeout_secs(&cfg_with_timeout(15)), 15);
    }

    #[test]
    fn connect_timeout_clamped() {
        assert_eq!(
            effective_connect_timeout_secs(&cfg_with_connect(600)),
            MAX_CONNECT_TIMEOUT_SECS
        );
    }
}
