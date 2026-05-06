//! `rutracker-cli search` — query the forum search.
//!
//! The CLI hides pagination from the user: `--limit` controls how many
//! results to return, and the [`crate::service::search_paginated`] helper
//! issues however many backend page requests are needed (rutracker's page
//! size is fixed at `PAGE_SIZE = 50`).

use std::io::{self, Write};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, NaiveDate, Utc};
use rutracker_api::TorrentSummary;

use crate::cli::SearchArgs;
use crate::client;
use crate::config::{Config, RunCtx};
use crate::output::{ColorMode, SearchOut, render_search};
use crate::progress::Progress;
use crate::service::{MAX_PAGES_PER_QUERY, SearchSpec, search_paginated};

struct Filters {
    min_seeds: Option<i64>,
    max_size: Option<u64>,
    since: Option<DateTime<Utc>>,
}

impl Filters {
    fn matches(&self, s: &TorrentSummary) -> bool {
        if let Some(min) = self.min_seeds {
            if s.seeds < min {
                return false;
            }
        }
        if let Some(max) = self.max_size {
            if s.size > max {
                return false;
            }
        }
        if let Some(since) = self.since {
            if s.registered < since {
                return false;
            }
        }
        true
    }
}

pub async fn run(mut args: SearchArgs, cfg: &Config, ctx: &RunCtx) -> Result<()> {
    args.query = expand_alias(&args.query, cfg)?;
    let progress = Progress::from_quiet(ctx.quiet);
    let filters = build_filters(&args)?;
    let has_filters = filters.min_seeds.is_some()
        || filters.max_size.is_some()
        || filters.since.is_some();

    progress.say("logging in...");
    let client = client::build_authenticated(cfg).await?;

    if args.total_only {
        // Single-page probe — only `total_count` is interesting.
        let resp = client
            .search(args.query.as_str())
            .sort(args.sort.into())
            .order(args.order.into())
            .page(1)
            .send()
            .await?;
        match cfg.output {
            crate::cli::OutputFormat::Json => {
                println!("{{\"total_count\":{}}}", resp.total_count);
            }
            crate::cli::OutputFormat::Csv | crate::cli::OutputFormat::Tsv | crate::cli::OutputFormat::Text => {
                println!("{}", resp.total_count);
            }
        }
        return Ok(());
    }

    let spec = SearchSpec {
        query: args.query.as_str(),
        sort: args.sort.into(),
        order: args.order.into(),
        forum: args.forum,
        limit: args.limit,
        has_filters,
    };
    let limit = args.limit;
    let paginated = search_paginated(
        &client,
        spec,
        |s| filters.matches(s),
        |page, collected| {
            progress.say(format!("fetching page {page} ({collected}/{limit} collected)..."));
        },
    )
    .await?;

    if paginated.hit_page_cap {
        progress.say(format!(
            "reached page cap ({MAX_PAGES_PER_QUERY}); filters too narrow to fill --limit"
        ));
    }

    let out = SearchOut {
        total_count: paginated.total_count,
        results: paginated.collected.iter().map(Into::into).collect(),
    };

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    if args.ids_only {
        for r in &out.results {
            writeln!(handle, "{}", r.id.get())?;
        }
    } else {
        let color = ColorMode::from_flags(ctx.no_color);
        render_search(&out, cfg.output, color, &mut handle)?;
    }
    handle.flush()?;
    Ok(())
}

fn build_filters(args: &SearchArgs) -> Result<Filters> {
    let max_size = args
        .max_size
        .as_deref()
        .map(parse_size)
        .transpose()
        .context("invalid --max-size")?;
    let since = args
        .since
        .as_deref()
        .map(parse_since)
        .transpose()
        .context("invalid --since")?;
    Ok(Filters {
        min_seeds: args.min_seeds,
        max_size,
        since,
    })
}

/// Parse a human-readable size like `500MB`, `1.5GiB`, `2G`. Recognises both
/// SI (1000-based) and binary (1024-based) suffixes; suffix-less numbers are
/// treated as bytes.
fn parse_size(s: &str) -> Result<u64> {
    let s = s.trim();
    let bytes = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &s[bytes.len()..];
    let value: f64 = bytes
        .trim()
        .parse()
        .map_err(|_| anyhow!("expected number, got {bytes:?}"))?;
    let multiplier: u64 = match suffix.to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "kib" => 1 << 10,
        "m" | "mb" => 1_000_000,
        "mib" => 1 << 20,
        "g" | "gb" => 1_000_000_000,
        "gib" => 1 << 30,
        "t" | "tb" => 1_000_000_000_000,
        "tib" => 1 << 40,
        other => return Err(anyhow!("unknown size suffix {other:?}")),
    };
    Ok((value * multiplier as f64) as u64)
}

/// Expand `:name` into the stored alias. Plain queries pass through.
fn expand_alias(query: &str, cfg: &Config) -> Result<String> {
    let Some(name) = query.strip_prefix(':') else {
        return Ok(query.to_string());
    };
    cfg.aliases
        .get(name)
        .cloned()
        .ok_or_else(|| anyhow!("unknown alias :{name} (define under `aliases:` in config)"))
}

fn parse_since(s: &str) -> Result<DateTime<Utc>> {
    let date = NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map_err(|e| anyhow!("expected YYYY-MM-DD ({e})"))?;
    let dt = date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| anyhow!("invalid date components"))?;
    Ok(DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn parse_size_decimal_suffixes() {
        assert_eq!(parse_size("500MB").unwrap(), 500_000_000);
        assert_eq!(parse_size("2G").unwrap(), 2_000_000_000);
        assert_eq!(parse_size("1tb").unwrap(), 1_000_000_000_000);
    }

    #[test]
    fn parse_size_binary_suffixes() {
        assert_eq!(parse_size("1.5GiB").unwrap(), (1.5 * (1u64 << 30) as f64) as u64);
        assert_eq!(parse_size("256kib").unwrap(), 256 * 1024);
    }

    #[test]
    fn parse_size_no_suffix_is_bytes() {
        assert_eq!(parse_size("4096").unwrap(), 4096);
    }

    #[test]
    fn parse_size_rejects_unknown_suffix() {
        assert!(parse_size("3pb").is_err());
        assert!(parse_size("garbage").is_err());
    }

    #[test]
    fn parse_since_iso_date() {
        let parsed = parse_since("2026-05-06").unwrap();
        assert_eq!(parsed.to_rfc3339(), "2026-05-06T00:00:00+00:00");
    }

    #[test]
    fn parse_since_rejects_garbage() {
        assert!(parse_since("not-a-date").is_err());
    }

    #[test]
    fn expand_alias_passthrough() {
        let cfg = Config::default();
        assert_eq!(expand_alias("ubuntu 24", &cfg).unwrap(), "ubuntu 24");
    }

    #[test]
    fn expand_alias_known() {
        let mut cfg = Config::default();
        cfg.aliases
            .insert("metal".into(), "(genre) metalcore".into());
        assert_eq!(expand_alias(":metal", &cfg).unwrap(), "(genre) metalcore");
    }

    #[test]
    fn expand_alias_unknown() {
        let cfg = Config::default();
        assert!(expand_alias(":missing", &cfg).is_err());
    }
}
