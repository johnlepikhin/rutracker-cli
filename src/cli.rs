//! clap-derived command-line interface definitions.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use rutracker_api::{InfoHash, Order, Sort, TopicId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    /// Human-readable, possibly coloured.
    Text,
    /// Pretty-printed JSON.
    Json,
    /// Comma-separated values (search results only).
    Csv,
    /// Tab-separated values (search results only).
    Tsv,
}

impl Default for OutputFormat {
    fn default() -> Self {
        Self::Text
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    ValueEnum,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum SortField {
    /// Topic registration time.
    Registered,
    /// Alphabetical title.
    Title,
    /// Total downloads.
    Downloads,
    /// Torrent size in bytes.
    Size,
    /// Last-message time on the topic.
    LastMessage,
    /// Active seeders (default).
    #[default]
    Seeds,
    /// Active leechers.
    Leeches,
}

impl From<SortField> for Sort {
    fn from(value: SortField) -> Self {
        match value {
            SortField::Registered => Sort::Registered,
            SortField::Title => Sort::Title,
            SortField::Downloads => Sort::Downloads,
            SortField::Size => Sort::Size,
            SortField::LastMessage => Sort::LastMessage,
            SortField::Seeds => Sort::Seeds,
            SortField::Leeches => Sort::Leeches,
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    ValueEnum,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum OrderDir {
    /// Ascending — smallest/oldest first.
    Asc,
    /// Descending — largest/newest first (default).
    #[default]
    Desc,
}

impl From<OrderDir> for Order {
    fn from(value: OrderDir) -> Self {
        match value {
            OrderDir::Asc => Order::Asc,
            OrderDir::Desc => Order::Desc,
        }
    }
}

#[derive(Debug, Parser)]
#[command(author, version, about = "Command-line client for rutracker.org", long_about = None)]
pub struct Cli {
    /// Path to YAML config file (default: $XDG_CONFIG_HOME/rutracker-cli/config.yaml).
    #[arg(short = 'c', long, global = true)]
    pub config: Option<PathBuf>,

    /// Override base URL (mirror).
    #[arg(long, global = true, env = "RUTRACKER_BASE_URL")]
    pub base_url: Option<String>,

    /// Override proxy URL (http(s):// or socks5h:// when built with --features socks).
    #[arg(long, global = true, env = "RUTRACKER_PROXY")]
    pub proxy: Option<String>,

    /// Output format.
    #[arg(short = 'o', long, global = true, value_enum)]
    pub output: Option<OutputFormat>,

    /// Verbose logging (debug level for rutracker_cli + rutracker_api).
    #[arg(short = 'v', long, global = true, conflicts_with = "quiet")]
    pub verbose: bool,

    /// Suppress progress messages on stderr; only errors remain.
    #[arg(short = 'q', long, global = true)]
    pub quiet: bool,

    /// Disable ANSI colors in output. Also honoured: NO_COLOR env, non-TTY stdout.
    #[arg(long, global = true)]
    pub no_color: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Search torrents on the forum.
    Search(SearchArgs),
    /// Show full topic page (HTML scraped).
    Topic(TopicArgs),
    /// Print magnet link for a topic.
    Magnet(MagnetArgs),
    /// Download .torrent file (requires login).
    Download(DownloadArgs),
    /// Peer statistics via api-v1 (batch up to 100).
    Peers(BatchTopicArgs),
    /// Info-hash by topic id via api-v1 (batch up to 100).
    Hash(BatchTopicArgs),
    /// Topic id by info-hash via api-v1 (batch up to 100).
    TopicId(BatchHashArgs),
    /// Full topic metadata via api-v1 (batch up to 100).
    Info(BatchTopicArgs),
    /// Configuration helpers.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Generate shell completions.
    Completions(CompletionsArgs),
    /// Print or open the URL for a topic.
    Open(OpenArgs),
    /// Decode a magnet URI into its parsed components (offline, no network).
    DecodeMagnet(DecodeMagnetArgs),
    /// Quick health check: login, API endpoint, configured services.
    Status,
    /// Interactive TUI: browse forums, search, preview, download.
    Tui(TuiArgs),
    /// Run as a Model Context Protocol (MCP) server on stdio.
    McpServe,
}

#[derive(Debug, clap::Args)]
pub struct TuiArgs {
    /// Optional initial query — fires a search as soon as the TUI starts.
    #[arg(long)]
    pub query: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct DecodeMagnetArgs {
    /// Magnet URI (single argument; quote it in the shell).
    pub uri: String,
}

#[derive(Debug, clap::Args)]
pub struct OpenArgs {
    /// Topic id.
    pub id: TopicId,
    /// Launch the system browser instead of just printing the URL.
    #[arg(short = 'b', long)]
    pub browser: bool,
}

#[derive(Debug, clap::Args)]
pub struct CompletionsArgs {
    /// Target shell.
    #[arg(value_enum)]
    pub shell: clap_complete::Shell,
}

#[derive(Debug, clap::Args)]
pub struct SearchArgs {
    /// Search query (Cyrillic OK).
    pub query: String,
    /// Sort field.
    #[arg(long, value_enum, default_value = "seeds")]
    pub sort: SortField,
    /// Sort direction.
    #[arg(long, value_enum, default_value = "desc")]
    pub order: OrderDir,
    /// Maximum number of results to return. The CLI fetches additional pages
    /// internally as needed.
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
    /// Print only topic IDs, one per line. Useful for `xargs`-style pipelines.
    #[arg(long)]
    pub ids_only: bool,
    /// Skip pagination and only print the total result count for the query.
    #[arg(long, conflicts_with_all = ["ids_only", "limit"])]
    pub total_only: bool,
    /// Drop results with fewer seeders than this.
    #[arg(long)]
    pub min_seeds: Option<i64>,
    /// Drop results larger than this. Accepts `1.5GiB`, `500MB`, `2G`, etc.
    #[arg(long)]
    pub max_size: Option<String>,
    /// Drop results registered before this date (YYYY-MM-DD, UTC).
    #[arg(long)]
    pub since: Option<String>,
    /// Restrict to a specific subforum (forum_id from rutracker URLs).
    #[arg(long)]
    pub forum: Option<u64>,
}

#[derive(Debug, clap::Args)]
pub struct TopicArgs {
    /// Topic id (numeric).
    pub id: TopicId,
}

#[derive(Debug, clap::Args)]
pub struct MagnetArgs {
    /// Topic id (numeric).
    pub id: TopicId,
    /// Copy the magnet to the system clipboard instead of printing it.
    /// Uses `wl-copy` / `xclip` / `xsel` / `arboard` (in that order); the
    /// chosen backend is reported on stderr.
    #[arg(long)]
    pub copy: bool,
}

#[derive(Debug, clap::Args)]
pub struct DownloadArgs {
    /// Topic id (numeric).
    pub id: TopicId,
    /// Explicit output file path. Default: <id>.torrent in current dir or --dir.
    #[arg(short = 'O', long = "output-file")]
    pub output_file: Option<PathBuf>,
    /// Output directory (file is named <id>.torrent inside). Created if missing.
    #[arg(short = 'D', long = "dir")]
    pub dir: Option<PathBuf>,
    /// Overwrite existing file (default: refuse).
    #[arg(short = 'f', long)]
    pub force: bool,
    /// After download, hand the .torrent off to a configured torrent client.
    #[arg(long, value_enum)]
    pub send: Option<TorrentClient>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TorrentClient {
    Transmission,
}

#[derive(Debug, clap::Args)]
pub struct BatchTopicArgs {
    /// One or more topic ids.
    #[arg(required = true, num_args = 1..)]
    pub ids: Vec<TopicId>,
}

#[derive(Debug, clap::Args)]
pub struct BatchHashArgs {
    /// One or more info-hashes (40 hex chars).
    #[arg(required = true, num_args = 1..)]
    pub hashes: Vec<InfoHash>,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print effective configuration after merging defaults / file / env / flags.
    Show,
    /// Print resolved config file path (whether or not it exists).
    Path,
    /// Create or update the YAML config file (interactive by default).
    Init(ConfigInitArgs),
}

#[derive(Debug, clap::Args)]
pub struct ConfigInitArgs {
    /// Username (skip the prompt). Combine with --password-stdin for scripts.
    #[arg(long)]
    pub username: Option<String>,
    /// Read password from stdin (one line). Otherwise prompt is hidden.
    #[arg(long)]
    pub password_stdin: bool,
    /// Overwrite an existing config file.
    #[arg(short = 'f', long)]
    pub force: bool,
}
