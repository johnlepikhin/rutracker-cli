//! Cross-cutting service helpers shared by the CLI subcommands and the MCP
//! server. The goal is one source of truth for "search rutracker, paginating
//! until we have N results" so a fix in pagination semantics doesn't have to
//! land in two places.

use anyhow::{Result, anyhow};
use rutracker_api::{AuthenticatedClient, Order, Sort, TorrentSummary};

/// Cap on how many backend pages we fetch in pursuit of the requested
/// `limit` after filtering. Prevents runaway pagination on aggressive
/// filters that match nothing.
pub const MAX_PAGES_PER_QUERY: u32 = 20;

/// Parameters for [`search_paginated`]. Bundled into a struct because clippy
/// (rightly) flags any 7+-arg fn signature.
pub struct SearchSpec<'a> {
    /// Free-text rutracker search query (Cyrillic OK; the library percent-
    /// encodes via cp1251 internally).
    pub query: &'a str,
    /// Server-side sort field.
    pub sort: Sort,
    /// Sort direction.
    pub order: Order,
    /// Optional subforum id (`f=` query param).
    pub forum: Option<u64>,
    /// Hard cap on collected results after filtering. Must be `>= 1`.
    pub limit: usize,
    /// `true` if any client-side filter is active. Gates the
    /// [`MAX_PAGES_PER_QUERY`] back-stop so unfiltered queries can still
    /// fetch the entire result set.
    pub has_filters: bool,
}

/// Outcome of [`search_paginated`].
pub struct PaginatedSearch {
    /// Total number of matching results on rutracker (across all pages).
    pub total_count: u32,
    /// Aggregated results, post-filter, capped at `limit`.
    pub collected: Vec<TorrentSummary>,
    /// True if pagination stopped because we hit `MAX_PAGES_PER_QUERY` while
    /// filters were active (i.e., `--limit` may not be filled).
    pub hit_page_cap: bool,
}

/// Run a multi-page search until `limit` filtered results are collected, or
/// until the query is exhausted, or until `MAX_PAGES_PER_QUERY` if filters
/// are active.
///
/// `keep` decides whether each backend row should be included in the output.
/// `on_progress` is invoked once per page request and receives `(page,
/// collected_so_far)` — emit a stderr line in CLI, log nothing in MCP.
pub async fn search_paginated(
    client: &AuthenticatedClient,
    spec: SearchSpec<'_>,
    mut keep: impl FnMut(&TorrentSummary) -> bool,
    mut on_progress: impl FnMut(u32, usize),
) -> Result<PaginatedSearch> {
    if spec.limit == 0 {
        return Err(anyhow!("SearchSpec::limit must be at least 1"));
    }
    let mut collected: Vec<TorrentSummary> = Vec::with_capacity(spec.limit.min(200));
    let mut total_count: u32 = 0;
    let mut total_pages: u32 = 0;
    let mut page: u32 = 1;
    let mut hit_page_cap = false;

    loop {
        on_progress(page, collected.len());

        let mut req = client
            .search(spec.query)
            .sort(spec.sort)
            .order(spec.order)
            .page(page);
        if let Some(forum) = spec.forum {
            req = req.forum(forum);
        }
        let resp = req.send().await?;

        if page == 1 {
            total_count = resp.total_count;
            total_pages = resp.total_pages;
        }

        for s in resp.results {
            if collected.len() >= spec.limit {
                break;
            }
            if !keep(&s) {
                continue;
            }
            collected.push(s);
        }

        if collected.len() >= spec.limit || page >= total_pages {
            break;
        }
        if spec.has_filters && page >= MAX_PAGES_PER_QUERY {
            hit_page_cap = true;
            break;
        }
        page += 1;
    }

    Ok(PaginatedSearch {
        total_count,
        collected,
        hit_page_cap,
    })
}
