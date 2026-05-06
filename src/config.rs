//! YAML configuration loading and merge with environment / CLI flags.

use std::collections::BTreeMap;
#[allow(unused_imports, reason = "PathBuf used in McpConfig and APIs below")]
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::cli::OutputFormat;

const DEFAULT_BASE_URL: &str = "https://rutracker.org";
const DEFAULT_USER_AGENT: &str = concat!("rutracker-cli/", env!("CARGO_PKG_VERSION"));
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
const DEFAULT_API_V1_BASE: &str = "https://api.rutracker.cc/v1/";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientsConfig {
    #[serde(default)]
    pub transmission: Option<TransmissionConfig>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConfig {
    /// Sandbox directory for the MCP `download` tool. When set, the tool
    /// rejects paths outside this directory (after canonicalisation). When
    /// unset, the tool refuses to download to local disk and only the
    /// `send_to_transmission` tool can save side-effects.
    pub download_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransmissionConfig {
    /// Full RPC URL, e.g. `http://localhost:9091/transmission/rpc`.
    pub url: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub auth: AuthConfig,
    pub base_url: String,
    pub proxy: Option<String>,
    pub timeout_secs: u64,
    pub connect_timeout_secs: u64,
    pub user_agent: String,
    pub output: OutputFormat,
    /// Override for the api-v1 base URL. The upstream library default
    /// (`https://api.t-ru.org/v1/`) no longer resolves; we point at
    /// `https://api.rutracker.cc/v1/` by default.
    pub api_v1_base: Option<String>,
    /// Named search aliases — `search :name` expands `:name` into the stored query.
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub clients: ClientsConfig,
    #[serde(default)]
    pub mcp: McpConfig,
}

/// Runtime context — global flags collected from CLI arguments. Kept separate
/// from [`Config`] so persisted/serialised state and per-invocation behaviour
/// don't get conflated.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunCtx {
    pub quiet: bool,
    pub no_color: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            auth: AuthConfig::default(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            proxy: None,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            connect_timeout_secs: DEFAULT_CONNECT_TIMEOUT_SECS,
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            output: OutputFormat::default(),
            api_v1_base: Some(DEFAULT_API_V1_BASE.to_string()),
            aliases: BTreeMap::new(),
            clients: ClientsConfig::default(),
            mcp: McpConfig::default(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialConfig {
    #[serde(default)]
    auth: Option<PartialAuth>,
    base_url: Option<String>,
    proxy: Option<String>,
    timeout_secs: Option<u64>,
    connect_timeout_secs: Option<u64>,
    user_agent: Option<String>,
    output: Option<OutputFormat>,
    api_v1_base: Option<String>,
    #[serde(default)]
    aliases: Option<BTreeMap<String, String>>,
    #[serde(default)]
    clients: Option<ClientsConfig>,
    #[serde(default)]
    mcp: Option<McpConfig>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialAuth {
    username: Option<String>,
    password: Option<String>,
}

/// Resolve the default config path: `$XDG_CONFIG_HOME/rutracker-cli/config.yaml`
/// or `$HOME/.config/rutracker-cli/config.yaml`.
pub fn default_config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("rutracker-cli").join("config.yaml")
}

/// Load configuration from the given file (or default path), merge with env
/// variables. Returns defaults when the file is missing.
pub fn load(path: Option<&Path>) -> Result<Config> {
    let resolved = path.map(Path::to_path_buf).unwrap_or_else(default_config_path);
    let mut cfg = Config::default();

    match std::fs::read_to_string(&resolved) {
        Ok(text) => {
            let partial: PartialConfig = serde_yaml::from_str(&text)
                .with_context(|| format!("failed to parse YAML config at {}", resolved.display()))?;
            apply_partial(&mut cfg, partial);
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Fine — no config file, use defaults.
        }
        Err(err) => {
            return Err(err).with_context(|| format!("failed to read config {}", resolved.display()));
        }
    }

    apply_env(&mut cfg);
    Ok(cfg)
}

fn apply_partial(cfg: &mut Config, p: PartialConfig) {
    if let Some(auth) = p.auth {
        if let Some(u) = auth.username {
            cfg.auth.username = Some(u);
        }
        if let Some(pw) = auth.password {
            cfg.auth.password = Some(pw);
        }
    }
    if let Some(v) = p.base_url {
        cfg.base_url = v;
    }
    if let Some(v) = p.proxy {
        cfg.proxy = Some(v);
    }
    if let Some(v) = p.timeout_secs {
        cfg.timeout_secs = v;
    }
    if let Some(v) = p.connect_timeout_secs {
        cfg.connect_timeout_secs = v;
    }
    if let Some(v) = p.user_agent {
        cfg.user_agent = v;
    }
    if let Some(v) = p.output {
        cfg.output = v;
    }
    if let Some(v) = p.api_v1_base {
        cfg.api_v1_base = Some(v);
    }
    if let Some(v) = p.aliases {
        cfg.aliases = v;
    }
    if let Some(v) = p.clients {
        cfg.clients = v;
    }
    if let Some(v) = p.mcp {
        cfg.mcp = v;
    }
}

fn apply_env(cfg: &mut Config) {
    if let Ok(v) = std::env::var("RUTRACKER_USER") {
        cfg.auth.username = Some(v);
    }
    if let Ok(v) = std::env::var("RUTRACKER_PASS") {
        cfg.auth.password = Some(v);
    }
    // Note: RUTRACKER_BASE_URL and RUTRACKER_PROXY are handled by clap on the
    // CLI side and overwrite via `apply_cli_overrides`.
}

/// Merge CLI flag overrides into the config.
pub fn apply_cli_overrides(
    cfg: &mut Config,
    base_url: Option<String>,
    proxy: Option<String>,
    output: Option<OutputFormat>,
) {
    if let Some(v) = base_url {
        cfg.base_url = v;
    }
    if let Some(v) = proxy {
        cfg.proxy = Some(v);
    }
    if let Some(v) = output {
        cfg.output = v;
    }
}
