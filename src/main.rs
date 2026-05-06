mod atomic;
mod cli;
mod client;
mod clipboard;
mod commands;
mod config;
mod mcp;
mod output;
mod progress;
mod service;
mod transmission;
mod tui;

use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use crate::cli::{Cli, Command};
use crate::config::RunCtx;

fn main() -> std::process::ExitCode {
    let parsed = Cli::parse();
    let log_to_file = matches!(parsed.command, Command::Tui(_)).then(tui_log_path);
    init_tracing(parsed.verbose, parsed.quiet, log_to_file);

    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("error: failed to start tokio runtime: {err}");
            return std::process::ExitCode::from(commands::EXIT_GENERIC as u8);
        }
    };

    let code = runtime.block_on(run(parsed));
    std::process::ExitCode::from(code as u8)
}

/// Where to send tracing output during a TUI session. Honours
/// `XDG_CACHE_HOME` then falls back to `$HOME/.cache`. Returning the path
/// also tells the TUI where to point the user when something goes wrong.
fn tui_log_path() -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."));
    cache.join("rutracker-cli").join("tui.log")
}

async fn run(cli: Cli) -> i32 {
    let Cli {
        config: config_path,
        base_url,
        proxy,
        output,
        verbose: _,
        quiet,
        no_color,
        command,
    } = cli;

    let result = run_inner(
        config_path.as_deref(),
        base_url,
        proxy,
        output,
        quiet,
        no_color,
        command,
    )
    .await;
    commands::exit_code_from(result)
}

async fn run_inner(
    config_path: Option<&std::path::Path>,
    base_url: Option<String>,
    proxy: Option<String>,
    output: Option<cli::OutputFormat>,
    quiet: bool,
    no_color: bool,
    command: Command,
) -> Result<()> {
    let mut cfg = config::load(config_path)?;
    config::apply_cli_overrides(&mut cfg, base_url, proxy, output);
    let ctx = RunCtx { quiet, no_color };

    match command {
        Command::Search(args) => commands::search::run(args, &cfg, &ctx).await,
        Command::Topic(args) => commands::topic::run(args, &cfg).await,
        Command::Magnet(args) => commands::magnet::run(args, &cfg).await,
        Command::Download(args) => commands::download::run(args, &cfg, &ctx).await,
        Command::Peers(args) => commands::api::run_peers(args, &cfg).await,
        Command::Hash(args) => commands::api::run_hash(args, &cfg).await,
        Command::TopicId(args) => commands::api::run_topic_id(args, &cfg).await,
        Command::Info(args) => commands::api::run_info(args, &cfg).await,
        Command::Config(sub) => commands::config::run(sub, &cfg, config_path),
        Command::Completions(args) => commands::completions::run(args),
        Command::Open(args) => commands::open::run(args, &cfg),
        Command::DecodeMagnet(args) => commands::decode_magnet::run(args, &cfg),
        Command::Status => commands::status::run(&cfg).await,
        Command::Tui(args) => tui::run(args, cfg, ctx.no_color).await,
        Command::McpServe => mcp::serve(cfg, ctx).await,
    }
}

fn init_tracing(verbose: bool, quiet: bool, log_to_file: Option<PathBuf>) {
    let default = match (verbose, quiet) {
        (true, _) => "rutracker_cli=debug,rutracker_api=debug",
        (_, true) => "error",
        _ => "warn,rutracker_cli=info",
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);

    if let Some(path) = log_to_file {
        // TUI takes the alt-screen, so anything that lands on stderr now
        // overwrites the rendered frame (this is what produced the
        // "WARN arboard…" line a user reported on top of the topics
        // list). Redirect to a session log instead.
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            Ok(file) => {
                builder.with_writer(Mutex::new(file)).init();
                return;
            }
            Err(e) => {
                // Last legitimate stderr message before the alt-screen
                // takes over: tells the user why their TUI logs are
                // missing. Acceptable one-shot leak.
                eprintln!(
                    "warning: could not open {} for TUI logs ({e}); falling back to stderr (will overlap the TUI)",
                    path.display()
                );
            }
        }
    }
    builder.with_writer(std::io::stderr).init();
}
