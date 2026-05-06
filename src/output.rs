//! Output rendering: text (human-readable) and JSON.
//!
//! Library response types (`SearchResults`, `Topic`, `PeerStats`, `TopicData`)
//! do not implement `Serialize`, so we define our own serializable shadow
//! structures and convert into them at the boundary.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;

use anyhow::Result;
use chrono::{DateTime, Utc};
use humansize::{BINARY, format_size};
use anstyle::{AnsiColor, Color, Reset, Style};
use rutracker_api::{
    InfoHash, PeerStats, Topic, TopicData, TopicId, TorrentSummary,
};
use serde::Serialize;
use serde_json::Value;

use crate::cli::OutputFormat;

#[derive(Debug, Clone, Copy)]
pub struct ColorMode {
    enabled: bool,
}

impl ColorMode {
    /// Decide whether to emit ANSI colors based on `--no-color`, `NO_COLOR`,
    /// and stdout TTY status. Pipes get plain output.
    pub fn from_flags(no_color_flag: bool) -> Self {
        use std::io::IsTerminal;
        let enabled = !no_color_flag
            && std::env::var_os("NO_COLOR").is_none()
            && std::io::stdout().is_terminal();
        Self { enabled }
    }

    fn paint(&self, style: Style, body: impl std::fmt::Display) -> String {
        if self.enabled {
            format!("{style}{body}{Reset}")
        } else {
            body.to_string()
        }
    }
}

fn seeds_style(seeds: i64) -> Style {
    if seeds <= 0 {
        Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red)))
    } else if seeds < 5 {
        Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow)))
    } else {
        Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green)))
    }
}

fn id_style() -> Style {
    Style::new().fg_color(Some(Color::Ansi(AnsiColor::Cyan)))
}

#[derive(Debug, Serialize)]
pub struct SearchOut {
    /// Total number of matching torrents on rutracker (across all pages).
    pub total_count: u32,
    /// Aggregated results, possibly spanning multiple internal pages.
    pub results: Vec<TorrentSummaryOut>,
}

/// One result row from a search response.
#[derive(Debug, Serialize)]
pub struct TorrentSummaryOut {
    /// Topic id.
    pub id: TopicId,
    /// Title shown on the search page.
    pub title: String,
    /// Original uploader's display name, when available.
    pub author: Option<String>,
    /// Forum / category leaf.
    pub category: String,
    /// Torrent size in bytes.
    pub size: u64,
    /// Active seeders (rutracker may report negative values rarely).
    pub seeds: i64,
    /// Active leechers.
    pub leeches: u32,
    /// Total downloads since registration.
    pub downloads: u32,
    /// Topic registration timestamp (UTC).
    pub registered: DateTime<Utc>,
    /// Russian moderation label (e.g. "проверено"), if known.
    pub state: Option<String>,
    /// Canonical URL of the topic page.
    pub url: String,
}

impl From<&TorrentSummary> for TorrentSummaryOut {
    fn from(s: &TorrentSummary) -> Self {
        Self {
            id: s.id,
            title: s.title.clone(),
            author: s.author.clone(),
            category: s.category.clone(),
            size: s.size,
            seeds: s.seeds,
            leeches: s.leeches,
            downloads: s.downloads,
            registered: s.registered,
            state: s.state.as_ref().map(ToString::to_string),
            url: s.url.clone(),
        }
    }
}


/// Detailed topic-page metadata.
#[derive(Debug, Serialize)]
pub struct TopicOut {
    /// Topic id.
    pub id: TopicId,
    /// Page title.
    pub title: String,
    /// Uploader's display name, when available.
    pub author: Option<String>,
    /// Forum breadcrumb path.
    pub category_path: Vec<String>,
    /// Torrent size in bytes (best effort; `0` when unparseable).
    pub size: u64,
    /// SHA-1 info-hash, when present in the page.
    pub info_hash: Option<InfoHash>,
    /// Magnet URI, when present in the page.
    pub magnet: Option<String>,
    /// Topic registration timestamp (UTC), when extractable.
    pub registered: Option<DateTime<Utc>>,
    /// Russian moderation label, if known.
    pub state: Option<String>,
    /// Canonical URL of the topic page.
    pub url: String,
}

impl From<&Topic> for TopicOut {
    fn from(t: &Topic) -> Self {
        Self {
            id: t.id,
            title: t.title.clone(),
            author: t.author.clone(),
            category_path: t.category_path.clone(),
            size: t.size,
            info_hash: t.info_hash,
            magnet: t.magnet.clone(),
            registered: t.registered,
            state: t.state.as_ref().map(ToString::to_string),
            url: t.url.clone(),
        }
    }
}

/// Peer statistics returned by the api-v1 `get_peer_stats` endpoint.
#[derive(Debug, Serialize)]
pub struct PeerStatsOut {
    /// Active seeders.
    pub seeders: i64,
    /// Active leechers.
    pub leechers: i64,
    /// Unix timestamp of the last seeder update.
    pub last_seen: i64,
}

impl From<&PeerStats> for PeerStatsOut {
    fn from(p: &PeerStats) -> Self {
        Self {
            seeders: p.seeders,
            leechers: p.leechers,
            last_seen: p.last_seen,
        }
    }
}

/// Full topic metadata from the api-v1 `get_tor_topic_data` endpoint.
#[derive(Debug, Serialize)]
pub struct TopicDataOut {
    /// Numeric subforum id.
    pub forum_id: Option<i64>,
    /// Internal id of the user who originally posted the topic.
    pub poster_id: Option<i64>,
    /// Topic title.
    pub topic_title: Option<String>,
    /// SHA-1 info-hash.
    pub info_hash: Option<InfoHash>,
    /// Torrent size in bytes.
    pub size: Option<u64>,
    /// Topic registration timestamp (Unix epoch).
    pub reg_time: Option<i64>,
    /// Internal moderation status code (see rutracker docs).
    pub tor_status: Option<i32>,
    /// Active seeders.
    pub seeders: Option<i64>,
    /// Active leechers.
    pub leechers: Option<i64>,
    /// Unix timestamp of the last seeder activity.
    pub seeder_last_seen: Option<i64>,
}

impl From<&TopicData> for TopicDataOut {
    fn from(d: &TopicData) -> Self {
        Self {
            forum_id: d.forum_id,
            poster_id: d.poster_id,
            topic_title: d.topic_title.clone(),
            info_hash: d.info_hash,
            size: d.size,
            reg_time: d.reg_time,
            tor_status: d.tor_status,
            seeders: d.seeders,
            leechers: d.leechers,
            seeder_last_seen: d.seeder_last_seen,
        }
    }
}

/// Render a [`SearchOut`] to `w`. JSON emits the whole struct; CSV/TSV emit
/// a flat per-row table with a header line (suitable for spreadsheet ingest);
/// `Text` prints a short header + a coloured table.
pub fn render_search(
    out: &SearchOut,
    format: OutputFormat,
    color: ColorMode,
    w: &mut impl Write,
) -> Result<()> {
    match format {
        OutputFormat::Json => write_json(w, out),
        OutputFormat::Csv => render_search_dsv(out, b',', w),
        OutputFormat::Tsv => render_search_dsv(out, b'\t', w),
        OutputFormat::Text => {
            writeln!(
                w,
                "TOTAL {} on rutracker, showing {}",
                out.total_count,
                out.results.len()
            )?;
            if out.results.is_empty() {
                return Ok(());
            }
            writeln!(w, "{:<10} {:>6} {:>10}  TITLE", "ID", "SEEDS", "SIZE")?;
            // Title column starts at byte 30; trim only when stdout is a TTY
            // and a width is reported. Pipes get the full title.
            let title_budget = stdout_title_budget(30);
            for r in &out.results {
                let size = format_size(r.size, BINARY);
                let title = match title_budget {
                    Some(n) => truncate_chars(&r.title, n),
                    None => std::borrow::Cow::Borrowed(r.title.as_str()),
                };
                let id = color.paint(id_style(), format!("{:<10}", r.id.get()));
                let seeds = color.paint(seeds_style(r.seeds), format!("{:>6}", r.seeds));
                writeln!(w, "{id} {seeds} {size:>10}  {title}")?;
            }
            Ok(())
        }
    }
}

/// Render a single [`TopicOut`] (page metadata). `Json` mode emits the
/// struct; `Text` mode prints `key: value` lines.
pub fn render_topic(out: &TopicOut, format: OutputFormat, w: &mut impl Write) -> Result<()> {
    match format {
        OutputFormat::Json => write_json(w, out),
        // Single-record renderers don't have a natural row format; CSV/TSV
        // fall back to text so pipes don't blow up.
        OutputFormat::Csv | OutputFormat::Tsv | OutputFormat::Text => {
            writeln!(w, "id:        {}", out.id)?;
            writeln!(w, "title:     {}", out.title)?;
            if let Some(a) = &out.author {
                writeln!(w, "author:    {a}")?;
            }
            writeln!(w, "category:  {}", out.category_path.join(" / "))?;
            writeln!(w, "size:      {}", format_size(out.size, BINARY))?;
            if let Some(h) = &out.info_hash {
                writeln!(w, "hash:      {h}")?;
            }
            if let Some(m) = &out.magnet {
                writeln!(w, "magnet:    {m}")?;
            }
            if let Some(r) = out.registered {
                writeln!(w, "registered: {}", r.format("%Y-%m-%d %H:%M:%S UTC"))?;
            }
            if let Some(s) = &out.state {
                writeln!(w, "state:     {s}")?;
            }
            writeln!(w, "url:       {}", out.url)?;
            Ok(())
        }
    }
}

/// Render peer-stats batch results. `requested` controls iteration order and
/// drives the `not found` fallback in text mode for IDs missing from `map`.
pub fn render_peers(
    requested: &[TopicId],
    map: &BTreeMap<TopicId, PeerStatsOut>,
    format: OutputFormat,
    w: &mut impl Write,
) -> Result<()> {
    match format {
        OutputFormat::Json => write_json(w, map),
        OutputFormat::Csv | OutputFormat::Tsv | OutputFormat::Text => {
            writeln!(w, "{:<10} {:>8} {:>8} {:>12}", "ID", "SEEDS", "LEECH", "LAST_SEEN")?;
            for id in requested {
                match map.get(id) {
                    Some(p) => writeln!(
                        w,
                        "{:<10} {:>8} {:>8} {:>12}",
                        id.get(),
                        p.seeders,
                        p.leechers,
                        p.last_seen
                    )?,
                    None => writeln!(w, "{:<10} {:>8} {:>8} {:>12}", id.get(), "-", "-", "not found")?,
                }
            }
            Ok(())
        }
    }
}

/// Render the topic-id → info-hash batch. Text mode prints tab-separated
/// rows; missing ids are rendered as `<id>\tnot found`.
pub fn render_hashes(
    requested: &[TopicId],
    map: &BTreeMap<TopicId, InfoHash>,
    format: OutputFormat,
    w: &mut impl Write,
) -> Result<()> {
    match format {
        OutputFormat::Json => write_json(w, map),
        OutputFormat::Csv | OutputFormat::Tsv | OutputFormat::Text => {
            for id in requested {
                match map.get(id) {
                    Some(h) => writeln!(w, "{}\t{}", id.get(), h)?,
                    None => writeln!(w, "{}\tnot found", id.get())?,
                }
            }
            Ok(())
        }
    }
}

/// Render reverse lookup info-hash → topic id. JSON mode produces a stable
/// `{hash: id}` map; text mode mirrors [`render_hashes`] but with hashes on
/// the left.
pub fn render_topic_ids(
    requested: &[InfoHash],
    map: &HashMap<InfoHash, TopicId>,
    format: OutputFormat,
    w: &mut impl Write,
) -> Result<()> {
    match format {
        OutputFormat::Json => {
            let serializable: BTreeMap<String, TopicId> =
                map.iter().map(|(h, id)| (h.to_string(), *id)).collect();
            write_json(w, &serializable)
        }
        OutputFormat::Csv | OutputFormat::Tsv | OutputFormat::Text => {
            for h in requested {
                match map.get(h) {
                    Some(id) => writeln!(w, "{h}\t{}", id.get())?,
                    None => writeln!(w, "{h}\tnot found")?,
                }
            }
            Ok(())
        }
    }
}

/// Render the api-v1 batch metadata. Text mode prints a `--- <id> ---`
/// block per topic with each available field on its own line.
pub fn render_topic_data(
    requested: &[TopicId],
    map: &BTreeMap<TopicId, TopicDataOut>,
    format: OutputFormat,
    w: &mut impl Write,
) -> Result<()> {
    match format {
        OutputFormat::Json => write_json(w, map),
        OutputFormat::Csv | OutputFormat::Tsv | OutputFormat::Text => {
            for id in requested {
                let Some(d) = map.get(id) else {
                    writeln!(w, "--- {id} --- not found")?;
                    continue;
                };
                writeln!(w, "--- {id} ---")?;
                if let Some(t) = &d.topic_title {
                    writeln!(w, "title:    {t}")?;
                }
                if let Some(s) = d.size {
                    writeln!(w, "size:     {}", format_size(s, BINARY))?;
                }
                if let Some(h) = &d.info_hash {
                    writeln!(w, "hash:     {h}")?;
                }
                if let Some(seeds) = d.seeders {
                    writeln!(w, "seeds:    {seeds}")?;
                }
                if let Some(l) = d.leechers {
                    writeln!(w, "leech:    {l}")?;
                }
                if let Some(forum) = d.forum_id {
                    writeln!(w, "forum_id: {forum}")?;
                }
                if let Some(reg) = d.reg_time {
                    writeln!(w, "reg_time: {reg}")?;
                }
                if let Some(status) = d.tor_status {
                    writeln!(w, "status:   {status}")?;
                }
            }
            Ok(())
        }
    }
}

/// Wrap any `Serialize` payload with a `topic_id` key. Lets MCP batch tools
/// (`peers`, `info`, …) reuse the existing `*Out` types for their JSON shape
/// instead of hand-rolling per-tool `serde_json::json!` literals.
///
/// Note: `T` must serialize as a JSON object (a struct with named fields, or
/// a serde-flatten-compatible map). Primitives, tuples and untagged enums
/// will produce nonsensical output because `#[serde(flatten)]` cannot merge
/// them with `topic_id`.
#[derive(Serialize)]
pub(crate) struct WithId<T: Serialize> {
    pub topic_id: u64,
    #[serde(flatten)]
    pub inner: T,
}

/// Produce the `{"topic_id": N, "found": false}` placeholder used by MCP
/// batch tools when an upstream lookup yielded no entry for an id.
pub(crate) fn not_found_topic(topic_id: u64) -> Value {
    serde_json::json!({ "topic_id": topic_id, "found": false })
}

fn render_search_dsv(out: &SearchOut, delim: u8, w: &mut impl Write) -> Result<()> {
    let d = delim as char;
    writeln!(
        w,
        "id{d}title{d}category{d}size{d}seeds{d}leeches{d}downloads{d}registered{d}url"
    )?;
    for r in &out.results {
        writeln!(
            w,
            "{}{d}{}{d}{}{d}{}{d}{}{d}{}{d}{}{d}{}{d}{}",
            r.id.get(),
            csv_escape(&r.title, delim),
            csv_escape(&r.category, delim),
            r.size,
            r.seeds,
            r.leeches,
            r.downloads,
            r.registered.to_rfc3339(),
            csv_escape(&r.url, delim)
        )?;
    }
    Ok(())
}

/// RFC 4180-style escape: quote if the field contains the delimiter, a
/// double-quote, CR or LF; double any embedded quotes. TSV variant uses the
/// same rule for safety even though tabs are uncommon in titles.
fn csv_escape(s: &str, delim: u8) -> std::borrow::Cow<'_, str> {
    let needs_quoting = s.bytes().any(|b| b == delim || b == b'"' || b == b'\n' || b == b'\r');
    if !needs_quoting {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    std::borrow::Cow::Owned(out)
}

fn write_json<T: Serialize>(w: &mut impl Write, value: &T) -> Result<()> {
    serde_json::to_writer_pretty(&mut *w, value)?;
    writeln!(w)?;
    Ok(())
}

/// Returns the column budget available for the trailing TITLE field on stdout
/// when stdout is a TTY with a known width. Returns `None` for pipes / unknown
/// width so the title is printed in full.
fn stdout_title_budget(prefix_columns: usize) -> Option<usize> {
    use std::io::IsTerminal;
    if !std::io::stdout().is_terminal() {
        return None;
    }
    let (terminal_size::Width(w), _) = terminal_size::terminal_size()?;
    let w = w as usize;
    if w <= prefix_columns + 4 {
        return None;
    }
    Some(w - prefix_columns)
}

fn truncate_chars(s: &str, max: usize) -> std::borrow::Cow<'_, str> {
    if s.chars().count() <= max {
        std::borrow::Cow::Borrowed(s)
    } else {
        let mut out = String::with_capacity(max);
        for ch in s.chars().take(max.saturating_sub(1)) {
            out.push(ch);
        }
        out.push('…');
        std::borrow::Cow::Owned(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize)]
    struct Inner {
        a: i64,
        b: String,
    }

    #[test]
    fn with_id_flattens_inner_struct() {
        let wrapped = WithId {
            topic_id: 42,
            inner: Inner {
                a: 7,
                b: "x".into(),
            },
        };
        let v = serde_json::to_value(&wrapped).unwrap();
        let obj = v.as_object().expect("WithId serialises as a JSON object");
        assert_eq!(obj.get("topic_id").and_then(Value::as_u64), Some(42));
        assert_eq!(obj.get("a").and_then(Value::as_i64), Some(7));
        assert_eq!(obj.get("b").and_then(Value::as_str), Some("x"));
        // No nested "inner" key — flatten is in effect.
        assert!(obj.get("inner").is_none());
    }

    #[test]
    fn not_found_topic_shape() {
        let v = not_found_topic(99);
        assert_eq!(v["topic_id"], serde_json::json!(99));
        assert_eq!(v["found"], serde_json::json!(false));
    }
}
