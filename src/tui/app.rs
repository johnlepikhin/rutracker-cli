//! In-memory state of the TUI.
//!
//! [`App`] owns the current screen, the search/topic-list, the optional
//! preview, the forum-tree cache and the input-bar state. It carries no
//! references to the rutracker client itself: networking happens in
//! [`super::run`] via spawned tasks that report back through `TuiEvent`s.

use std::collections::{HashMap, VecDeque};

use ratatui::layout::Rect;
use ratatui::widgets::ListState;
use rutracker_api::{ForumCategory, Topic, TopicId, TorrentSummary};

use crate::cli::{OrderDir, SortField};

/// Upper bound on `App::preview_cache` size. The preview pane caches
/// fully-parsed `Topic` payloads (HTML excerpts, magnets, info-hashes)
/// that can run a few KB each; without a cap a long browsing session
/// would grow the heap by a few hundred MB.
const PREVIEW_CACHE_CAPACITY: usize = 256;

/// Active pane inside the forum-browse screen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PickerPane {
    /// Categories list on the left.
    #[default]
    Categories,
    /// Forums list on the right.
    Forums,
}

/// Top-level screen the user is on. The default is [`Screen::ForumBrowse`].
/// Navigation:
///   ForumBrowse  -- Enter on a forum -->  Topics
///   ForumBrowse  -- /                  -->  SearchResults
///   Topics       -- Esc / Backspace    -->  ForumBrowse
///   SearchResults -- Esc                -->  ForumBrowse
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Screen {
    /// Browse the forum tree: categories on the left, forums in the
    /// selected category on the right. Hitting Enter on a forum drills
    /// into [`Screen::Topics`].
    #[default]
    ForumBrowse,
    /// List of topics inside a specific forum.
    Topics {
        forum_id: u64,
        forum_name: String,
    },
    /// Free-text search results (possibly filtered by forum).
    SearchResults,
}

/// Transient overlay shown on top of any screen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    #[default]
    None,
    /// `/` was pressed: the input bar accepts character input until `Enter`
    /// (fires search) or `Esc` (cancel).
    EditQuery,
    /// `?` was pressed: the help overlay is open.
    Help,
}

#[derive(Debug, Default)]
pub struct App {
    pub screen: Screen,
    pub overlay: Overlay,

    /// `--no-color` / `NO_COLOR` env / non-tty stdout. When set, every
    /// styled span in the renderer must fall back to the terminal default.
    pub no_color: bool,

    /// Whether the right-hand preview pane is shown on the results screen.
    /// Defaults to `false` so the topic list gets the full width and we
    /// don't fire a `viewtopic.php` request for every row the user scrolls
    /// past. Toggled with Enter; closed by either Enter again or Esc.
    pub preview_visible: bool,

    // ---- In-flight task de-duplication ---------------------------------
    /// Topic id whose magnet is being fetched and copied to the clipboard.
    /// Repeated `m` presses while this is `Some(_)` are ignored to prevent
    /// spawning parallel `get_magnet_link` requests for the same topic.
    pub magnet_inflight: Option<TopicId>,
    /// Topic id whose magnet is being fetched and handed to `xdg-open`.
    /// Same role as [`magnet_inflight`] for the `M` key.
    pub magnet_open_inflight: Option<TopicId>,
    /// `true` while `spawn_forum_fetch` is running. Stops Ctrl-R / F5 from
    /// stacking parallel requests on slow networks.
    pub forums_loading: bool,

    // ---- Search query state --------------------------------------------
    pub query: String,
    pub query_buffer: String, // staged value while in EditQuery
    pub sort: SortField,
    pub order: OrderDir,
    /// Currently active forum filter for the search/topic listing. In
    /// [`Screen::Topics`] this is always `Some(forum_id)`. In
    /// [`Screen::SearchResults`] it may be `Some` if the user opened search
    /// while a forum was selected.
    pub forum: Option<u64>,

    // ---- Results (topics or search hits) -------------------------------
    pub total_count: u32,
    pub results: Vec<TorrentSummary>,
    pub selected: usize,
    /// Last successfully fetched backend page (1-based). 0 means no fetch
    /// has completed yet for the current query.
    pub current_page: u32,
    /// `total_pages` reported by rutracker for the current query.
    pub total_pages: u32,

    // ---- Preview -------------------------------------------------------
    /// Cached preview by topic id; populated lazily after a debounce.
    /// Capped at [`PREVIEW_CACHE_CAPACITY`] entries — see
    /// [`App::cache_preview`] for the FIFO eviction.
    pub preview_cache: HashMap<u64, Topic>,
    /// Insertion order so we can evict the oldest entry when the cache
    /// reaches [`PREVIEW_CACHE_CAPACITY`].
    pub preview_cache_order: VecDeque<u64>,

    // ---- Forum tree ----------------------------------------------------
    pub forums: Option<Vec<ForumCategory>>,
    pub forum_browse_cat: usize,
    pub forum_browse_forum: usize,
    pub forum_browse_focus: PickerPane,

    // ---- UX state ------------------------------------------------------
    pub status: String,
    pub searching: bool,
    pub should_quit: bool,

    // ---- Mouse hit-test --------------------------------------------------
    /// Rectangles populated during `view::render` so mouse clicks can be
    /// mapped back to the list item the user pointed at. Each is `None`
    /// until the first frame is drawn (or when the corresponding widget
    /// isn't currently visible).
    pub area_input: Option<Rect>,
    pub area_results: Option<Rect>,
    pub area_browse_cats: Option<Rect>,
    pub area_browse_forums: Option<Rect>,

    /// Persistent list state — needed so the rendered scroll offset survives
    /// across frames and so mouse clicks can translate `(y - area.top)` to
    /// an absolute item index via `state.offset()`.
    pub results_state: ListState,
    pub browse_cat_state: ListState,
    pub browse_forum_state: ListState,
}

impl App {
    /// Build an initial [`App`] state for one TUI session.
    ///
    /// `initial_query` is taken from the `--query` CLI flag: when present,
    /// the app starts on [`Screen::SearchResults`] with the query already
    /// staged in `query_buffer`, expecting the caller to dispatch the
    /// first page fetch immediately. When `None`, the app lands on
    /// [`Screen::ForumBrowse`] and waits for the forum tree to load.
    ///
    /// `no_color` disables every `Color::*` style in the renderer (see
    /// `view::hint_style`, `view::spinner_glyph`, etc.) so monochrome /
    /// `--no-color` / `NO_COLOR` users get structural styling only
    /// (`Modifier::BOLD` / `REVERSED`).
    pub fn new(initial_query: Option<String>, no_color: bool) -> Self {
        let has_query = initial_query.is_some();
        Self {
            screen: if has_query { Screen::SearchResults } else { Screen::ForumBrowse },
            overlay: Overlay::None,
            no_color,
            preview_visible: false,
            magnet_inflight: None,
            magnet_open_inflight: None,
            forums_loading: false,
            query: String::new(),
            query_buffer: initial_query.unwrap_or_default(),
            sort: SortField::Seeds,
            order: OrderDir::Desc,
            forum: None,
            total_count: 0,
            results: Vec::new(),
            selected: 0,
            current_page: 0,
            total_pages: 0,
            preview_cache: HashMap::new(),
            preview_cache_order: VecDeque::new(),
            forums: None,
            forum_browse_cat: 0,
            forum_browse_forum: 0,
            forum_browse_focus: PickerPane::Categories,
            // Single welcome message regardless of --query: forum tree is
            // always fetched (even when a query was passed via flag, we still
            // load it for the eventual Esc path back to ForumBrowse).
            status: if has_query {
                "logging in and starting search…".to_string()
            } else {
                "logging in and loading forum tree…   press / to search, ? for help, q to quit"
                    .to_string()
            },
            searching: false,
            should_quit: false,
            area_input: None,
            area_results: None,
            area_browse_cats: None,
            area_browse_forums: None,
            results_state: ListState::default(),
            browse_cat_state: ListState::default(),
            browse_forum_state: ListState::default(),
        }
    }

    pub fn selected_topic_id(&self) -> Option<TopicId> {
        self.results.get(self.selected).map(|s| s.id)
    }

    pub fn selected_summary(&self) -> Option<&TorrentSummary> {
        self.results.get(self.selected)
    }

    pub fn cached_preview(&self) -> Option<&Topic> {
        self.selected_topic_id().and_then(|id| self.preview_cache.get(&id.get()))
    }

    /// True when there's at least one more backend page we can fetch for the
    /// current query.
    pub fn has_more_pages(&self) -> bool {
        self.current_page > 0 && self.current_page < self.total_pages
    }

    /// True when the focused screen is showing a list of torrents (topics
    /// inside a forum, or search results).
    pub fn on_results_screen(&self) -> bool {
        matches!(self.screen, Screen::Topics { .. } | Screen::SearchResults)
    }

    /// Insert a parsed [`Topic`] into the preview cache, evicting the
    /// oldest entry when the cache is full. Re-caching an existing topic
    /// id refreshes its position so it isn't evicted next.
    pub fn cache_preview(&mut self, topic: Topic) {
        let id = topic.id.get();
        if self.preview_cache.insert(id, topic).is_some() {
            // Already present — just bump it to the back of the queue so
            // it isn't picked as the next eviction victim.
            if let Some(pos) = self.preview_cache_order.iter().position(|&x| x == id) {
                self.preview_cache_order.remove(pos);
            }
        }
        self.preview_cache_order.push_back(id);
        while self.preview_cache_order.len() > PREVIEW_CACHE_CAPACITY {
            if let Some(victim) = self.preview_cache_order.pop_front() {
                self.preview_cache.remove(&victim);
            }
        }
    }
}

/// Russian-aware plural ending picker.
///
/// Rutracker is a Russian community, so even our English UI labels still
/// pass numbers through this helper: callers that supply English forms
/// degrade gracefully (`one == few == many == "results"` collapses to a
/// flat `"results"`), while a future Russian translation can pass the
/// proper triplet `("результат", "результата", "результатов")`.
///
/// Rules follow Slavic grammatical agreement:
/// - 11–14 → `many` (handled before the trailing-digit check).
/// - trailing 1 → `one` (1, 21, 101 …).
/// - trailing 2–4 → `few` (2–4, 22–24, …).
/// - everything else → `many`.
///
/// # Examples
/// ```ignore
/// assert_eq!(plural(1, "result", "results", "results"), "result");
/// assert_eq!(plural(11, "результат", "результата", "результатов"), "результатов");
/// ```
pub fn plural(n: u64, one: &'static str, few: &'static str, many: &'static str) -> &'static str {
    let n100 = n % 100;
    if (11..=14).contains(&n100) {
        return many;
    }
    match n % 10 {
        1 => one,
        2..=4 => few,
        _ => many,
    }
}

#[cfg(test)]
mod plural_tests {
    use super::plural;

    #[test]
    fn russian_rules() {
        let ru = |n| plural(n, "результат", "результата", "результатов");
        assert_eq!(ru(0), "результатов");
        assert_eq!(ru(1), "результат");
        assert_eq!(ru(2), "результата");
        assert_eq!(ru(4), "результата");
        assert_eq!(ru(5), "результатов");
        assert_eq!(ru(10), "результатов");
        assert_eq!(ru(11), "результатов");
        assert_eq!(ru(14), "результатов");
        assert_eq!(ru(15), "результатов");
        assert_eq!(ru(21), "результат");
        assert_eq!(ru(22), "результата");
        assert_eq!(ru(101), "результат");
        assert_eq!(ru(111), "результатов");
        assert_eq!(ru(124), "результата");
    }

    #[test]
    fn english_collapses_when_few_equals_many() {
        let en = |n| plural(n, "result", "results", "results");
        assert_eq!(en(0), "results");
        assert_eq!(en(1), "result");
        assert_eq!(en(2), "results");
        assert_eq!(en(99), "results");
    }
}

/// Events produced by background tasks; consumed by the main event loop and
/// applied to [`App`].
#[derive(Debug)]
pub enum TuiEvent {
    SearchStarted,
    /// One page of results landed. `is_first` tells the UI whether to
    /// replace the existing list (new query / new forum) or append
    /// (infinite scroll).
    PageDone {
        is_first: bool,
        page: u32,
        total: u32,
        total_pages: u32,
        results: Vec<TorrentSummary>,
    },
    SearchFailed(String),
    PreviewDone(Box<Topic>),
    PreviewFailed {
        topic_id: u64,
        error: String,
    },
    ForumsLoaded(Vec<ForumCategory>),
    ForumsFailed(String),
    DownloadDone {
        topic_id: u64,
        path: String,
        bytes: usize,
    },
    DownloadFailed {
        topic_id: u64,
        error: String,
    },
    Status(String),
    /// Marks a magnet-related background task as finished so the App can
    /// drop its in-flight flag and accept new presses of the same key.
    /// `kind` distinguishes "copy to clipboard" (`m`) from "open via
    /// xdg-open" (`M`); `status` is the human-readable line to display.
    MagnetDone {
        kind: MagnetActionKind,
        topic_id: u64,
        status: String,
    },
}

/// Which magnet-related action a [`TuiEvent::MagnetDone`] is reporting
/// on. Used for two purposes: deciding which in-flight slot
/// (`magnet_inflight` vs `magnet_open_inflight`) to clear, and tailoring
/// the recovery hint in the status message (the `m`-flow points the user
/// at `M` and `d`; the `M`-flow just suggests retrying `M`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MagnetActionKind {
    /// Triggered by `m` — clipboard copy via `tui::clipboard::copy`.
    Copy,
    /// Triggered by `M` — hand the magnet URL to the system handler
    /// (`xdg-open` / `open` / `cmd /C start`).
    Open,
}
