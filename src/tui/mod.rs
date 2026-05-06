//! Interactive TUI for rutracker-cli.
//!
//! Default screen is the forum browser (categories on the left, forums in
//! the selected category on the right). Hitting Enter on a forum drills
//! into the [`Screen::Topics`] view — a list of all torrents in that
//! forum, fetched page-by-page through `tracker.php?nm=*&f=N`. From any
//! screen the user can press `/` to jump into a free-text search.
//!
//! Architecture: a single tokio task runs the UI; networking happens in
//! `tokio::spawn`-ed background tasks that report results via an `mpsc`
//! channel. Preview fetches are debounced (200 ms) so scrolling doesn't
//! fire a request per row.

mod app;
mod events;
mod term;
mod view;

use crate::clipboard;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use crossterm::event::{Event, EventStream, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use futures::StreamExt;
use ratatui::layout::Rect;
use rutracker_api::{AuthenticatedClient, TopicId};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::cli::TuiArgs;
use crate::client;
use crate::commands::download::download_to_path;
use crate::commands::open::launch as launch_browser;
use crate::config::Config;

use self::app::{App, MagnetActionKind, Overlay, PickerPane, Screen, TuiEvent};
use self::events::{Action, map as map_key};
use self::term::TermGuard;

const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(200);
const PREFETCH_THRESHOLD: usize = 5;
/// Repaint cadence while a background task is in flight — drives the
/// animated status spinner. 100 ms ≈ 10 FPS, matches the standard braille
/// dot frequency without burning CPU on idle redraws.
const SPINNER_TICK: Duration = Duration::from_millis(100);

/// Coarse category of a backend error, decided once and rendered into
/// status text by [`classify_error`]. Keeping the categorisation in a
/// dedicated enum (instead of inline `if … contains …`) makes it
/// testable and gives downstream features (icon-only status, structured
/// telemetry) a single source of truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    /// `xdg-open` / `open` not installed (minimal Linux / container) or
    /// any process spawn that hit ENOENT.
    NoSystemHandler,
    /// Session cookie missing / invalidated server-side.
    NotAuthenticated,
    /// DNS / TCP / socket-level failure.
    Network,
    /// Read or connect timed out.
    Timeout,
    /// HTTP 429 or text-based rate-limit indicator.
    RateLimited,
    /// HTTP 403.
    Forbidden,
    /// HTTP 5xx.
    ServerError,
    /// Upstream HTML parse failure (rutracker layout changed).
    Parse,
    /// Catch-all when nothing more specific matched.
    Other,
}

/// Bucket a stringified error into one of the known [`ErrorKind`]s.
///
/// `rutracker-api` errors flow through `anyhow::Error` and ultimately
/// reach the TUI as `format!("{e:#}")` (we don't keep the typed error
/// across the mpsc channel, since the strings already mention the
/// rutracker-side `Error::*` variant via `thiserror`'s `Display`). The
/// substring match is therefore both reliable for our own backend's
/// `Display` output and tolerant of OS-level errors that bubble up from
/// `std::process::Command`.
pub(crate) fn classify_kind(raw: &str) -> ErrorKind {
    let lower = raw.to_lowercase();
    if lower.contains("no such file")
        || lower.contains("enoent")
        || lower.contains("os error 2")
        || (lower.contains("failed to spawn") && lower.contains("xdg-open"))
    {
        return ErrorKind::NoSystemHandler;
    }
    if lower.contains("notauthenticated")
        || lower.contains("not authenticated")
        || lower.contains("login form")
        || lower.contains("login required")
        || lower.contains("session expired")
    {
        return ErrorKind::NotAuthenticated;
    }
    if lower.contains("connection refused")
        || lower.contains("dns")
        || lower.contains("connect error")
        || lower.contains("network is unreachable")
    {
        return ErrorKind::Network;
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return ErrorKind::Timeout;
    }
    if lower.contains("429") || lower.contains("rate limited") || lower.contains("rate-limited") {
        return ErrorKind::RateLimited;
    }
    if lower.contains("403") || lower.contains("forbidden") {
        return ErrorKind::Forbidden;
    }
    if lower.contains("500")
        || lower.contains("502")
        || lower.contains("503")
        || lower.contains("504")
    {
        return ErrorKind::ServerError;
    }
    if lower.contains("parse") || lower.contains("html parsing") {
        return ErrorKind::Parse;
    }
    ErrorKind::Other
}

/// Render a backend error into a `(prefix, status-message)` pair fit for
/// the status bar. The prefix is a single ASCII glyph (`[!]`, `[~]`,
/// `[?]`) that survives monochrome terminals; the message includes a
/// recovery hint (key to press) for every category we know about.
fn classify_error(raw: &str) -> (&'static str, String) {
    use ErrorKind::*;
    match classify_kind(raw) {
        NoSystemHandler => (
            "[!]",
            "no system magnet handler available (xdg-open missing) — press 'm' to copy the magnet or 'd' for the .torrent".to_string(),
        ),
        NotAuthenticated => (
            "[!]",
            "session expired — restart rutracker-cli tui to re-login".to_string(),
        ),
        Network => (
            "[!]",
            "network error — check the connection and try Ctrl-R".to_string(),
        ),
        Timeout => ("[!]", "timed out — server is slow, try again".to_string()),
        RateLimited => (
            "[~]",
            "rate-limited by rutracker — wait a few seconds before retrying".to_string(),
        ),
        Forbidden => (
            "[!]",
            "forbidden — your account may not have access to this section".to_string(),
        ),
        ServerError => (
            "[!]",
            format!("rutracker server error — try again in a moment ({raw})"),
        ),
        Parse => (
            "[?]",
            format!("rutracker layout changed and the parser couldn't keep up ({raw})"),
        ),
        Other => ("[!]", raw.to_string()),
    }
}

pub async fn run(args: TuiArgs, cfg: Config, no_color_flag: bool) -> Result<()> {
    use std::io::IsTerminal;
    if !std::io::stdout().is_terminal() {
        anyhow::bail!("`tui` needs a TTY on stdout");
    }

    // Honour --no-color, NO_COLOR env, and dumb/monochrome terminals.
    // `TERM=dumb` is the conventional signal that the terminal can't render
    // ANSI styling at all; falling back to default colours there keeps the
    // status bar and lists legible.
    let no_color = no_color_flag
        || std::env::var_os("NO_COLOR").is_some()
        || std::env::var("TERM").map(|t| t == "dumb").unwrap_or(false);

    let auth = client::build_authenticated(&cfg)
        .await
        .context("rutracker login failed")?;
    let auth = Arc::new(auth);
    let cfg = Arc::new(cfg);

    let mut term = TermGuard::enter()?;
    let mut app = App::new(args.query.clone(), no_color);
    let (tx, mut rx) = mpsc::channel::<TuiEvent>(64);

    spawn_forum_fetch(auth.clone(), tx.clone());

    if args.query.is_some() {
        app.query = app.query_buffer.clone();
        spawn_first_page(auth.clone(), &mut app, tx.clone());
        app.searching = true;
        app.status = format!("searching for {:?}…", app.query);
    }

    let mut events = EventStream::new();
    let mut preview_deadline: Option<Instant> = None;
    // Repaints while at least one background task is running so the spinner
    // glyph in the status bar actually animates. We tick on a fixed cadence
    // rather than driving the spinner inside the renderer because the
    // ratatui draw is gated by `tokio::select!` on real events / channel
    // messages — without an explicit ticker the screen freezes.
    let mut spinner = tokio::time::interval(SPINNER_TICK);
    spinner.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        term.terminal().draw(|f| view::render(f, &mut app))?;

        let next_tick = preview_deadline
            .map(tokio::time::sleep_until)
            .map(|s| Box::pin(s) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>);

        tokio::select! {
            Some(Ok(ev)) = events.next() => {
                match ev {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        if let Some(action) = map_key(key, &app) {
                            handle_action(action, &mut app, auth.clone(), &cfg, tx.clone(), &mut preview_deadline).await;
                        }
                    }
                    Event::Mouse(me) => {
                        handle_mouse(me, &mut app, &auth, &tx, &mut preview_deadline);
                    }
                    Event::Resize(_, _) => {
                        // Invalidate cached hit-test rectangles so the next
                        // frame re-records them at the new geometry; without
                        // this, mouse clicks land on stale list rows after a
                        // resize.
                        app.area_input = None;
                        app.area_results = None;
                        app.area_browse_cats = None;
                        app.area_browse_forums = None;
                    }
                    _ => {}
                }
            }
            Some(ev) = rx.recv() => {
                apply_event(ev, &mut app);
            }
            _ = async { if let Some(t) = next_tick { t.await } else { std::future::pending().await } } => {
                preview_deadline = None;
                if app.on_results_screen() {
                    if let Some(id) = app.selected_topic_id() {
                        if !app.preview_cache.contains_key(&id.get()) {
                            spawn_preview(auth.clone(), id, tx.clone());
                        }
                    }
                }
            }
            _ = spinner.tick(), if app.searching => {
                // The branch body is intentionally empty — `tokio::select!`
                // already wakes the loop, the redraw at the top of the next
                // iteration animates the spinner glyph.
            }
        }

        if app.should_quit {
            break;
        }
    }

    Ok(())
}

async fn handle_action(
    action: Action,
    app: &mut App,
    auth: Arc<AuthenticatedClient>,
    cfg: &Arc<Config>,
    tx: mpsc::Sender<TuiEvent>,
    preview_deadline: &mut Option<Instant>,
) {
    match action {
        Action::Quit => app.should_quit = true,
        Action::EnterEditQuery => {
            app.query_buffer = app.query.clone();
            app.overlay = Overlay::EditQuery;
        }
        Action::LeaveEditQuery => {
            app.overlay = Overlay::None;
        }
        Action::ApplyQuery => {
            app.query = app.query_buffer.trim().to_string();
            app.overlay = Overlay::None;
            if app.query.is_empty() && app.forum.is_none() {
                // Empty query + no forum filter would scrape the full
                // tracker.php with no constraints — confusing and slow.
                // Bail with a clear hint instead.
                app.status =
                    "type a query or pick a forum first (Esc to cancel)".to_string();
                return;
            }
            if !app.query.is_empty() || app.forum.is_some() {
                app.screen = Screen::SearchResults;
                app.searching = true;
                app.status = if app.query.is_empty() {
                    format!("listing forum {}…", app.forum.unwrap())
                } else {
                    format!("searching for {:?}…", app.query)
                };
                spawn_first_page(auth.clone(), app, tx.clone());
            }
        }
        Action::InsertChar(c) => {
            app.query_buffer.push(c);
        }
        Action::DeleteChar => {
            app.query_buffer.pop();
        }
        Action::Up => match app.screen {
            Screen::ForumBrowse => browse_step(app, -1),
            _ => {
                move_selection(app, -1, preview_deadline);
                maybe_prefetch(app, &auth, &tx);
            }
        },
        Action::Down => match app.screen {
            Screen::ForumBrowse => browse_step(app, 1),
            _ => {
                move_selection(app, 1, preview_deadline);
                maybe_prefetch(app, &auth, &tx);
            }
        },
        Action::PageUp => match app.screen {
            Screen::ForumBrowse => browse_step(app, -10),
            _ => {
                move_selection(app, -10, preview_deadline);
                maybe_prefetch(app, &auth, &tx);
            }
        },
        Action::PageDown => match app.screen {
            Screen::ForumBrowse => browse_step(app, 10),
            _ => {
                move_selection(app, 10, preview_deadline);
                maybe_prefetch(app, &auth, &tx);
            }
        },
        Action::Top => match app.screen {
            Screen::ForumBrowse => browse_step(app, i32::MIN / 2),
            _ => move_selection(app, i32::MIN / 2, preview_deadline),
        },
        Action::Bottom => match app.screen {
            Screen::ForumBrowse => browse_step(app, i32::MAX / 2),
            _ => {
                move_selection(app, i32::MAX / 2, preview_deadline);
                maybe_prefetch(app, &auth, &tx);
            }
        },
        Action::Confirm => match app.screen {
            Screen::ForumBrowse => drill_into_forum(app, auth.clone(), tx.clone()),
            _ => {
                // Enter toggles the preview pane on the results screen.
                // Opening fires an immediate fetch (no debounce) for the
                // current row when the cache is cold; closing keeps the
                // cache so the next Enter is instant.
                if app.preview_visible {
                    app.preview_visible = false;
                    app.status =
                        "preview closed — Enter to open again, Esc to back"
                            .to_string();
                } else {
                    match app.selected_topic_id() {
                        Some(id) => {
                            app.preview_visible = true;
                            // Below the narrow-terminal threshold the
                            // renderer collapses to a single column and
                            // never paints the preview pane, even with
                            // `preview_visible == true`. Tell the user
                            // why nothing visibly changed instead of
                            // letting them think Enter is broken.
                            let too_narrow = matches!(
                                crossterm::terminal::size(),
                                Ok((w, _)) if w < view::NARROW_BREAKPOINT
                            );
                            if too_narrow {
                                app.status = format!(
                                    "preview pane needs ≥{} cols — magnet ('m'/'M') and download ('d') still work for topic {id}",
                                    view::NARROW_BREAKPOINT
                                );
                            } else if !app.preview_cache.contains_key(&id.get()) {
                                app.status = format!("fetching topic {id} preview…");
                                spawn_preview(auth.clone(), id, tx.clone());
                            } else {
                                app.status = format!("preview for topic {id}");
                            }
                        }
                        None => {
                            app.status = "no topic to preview".to_string();
                        }
                    }
                }
            }
        },
        Action::BackToForumBrowse => {
            // Two-level back: when the preview pane is open, the first Esc
            // / Backspace just closes it (results list stays put). A second
            // press leaves the results screen and returns to ForumBrowse.
            if app.preview_visible && app.on_results_screen() {
                app.preview_visible = false;
                app.status =
                    "preview closed — press Esc again to return to the forum list"
                        .to_string();
                return;
            }
            app.screen = Screen::ForumBrowse;
            app.results.clear();
            app.selected = 0;
            app.current_page = 0;
            app.total_pages = 0;
            app.total_count = 0;
            app.status =
                "browsing forums — Enter on a forum to open its topics, / to search"
                    .to_string();
        }
        Action::ToggleHelp => {
            app.overlay = if app.overlay == Overlay::Help {
                Overlay::None
            } else {
                Overlay::Help
            };
        }
        Action::Download => {
            let Some(s) = app.selected_summary() else {
                app.status = "no topic selected to download".to_string();
                return;
            };
            let path = PathBuf::from(format!("{}.torrent", s.id.get()));
            let id = s.id;
            app.status = format!("downloading topic {} → {}", id, path.display());
            let auth_c = auth.clone();
            let tx_c = tx.clone();
            tokio::spawn(async move {
                let ev = match download_to_path(&auth_c, id, &path, false).await {
                    Ok(bytes) => TuiEvent::DownloadDone {
                        topic_id: id.get(),
                        path: path.display().to_string(),
                        bytes,
                    },
                    Err(e) => TuiEvent::DownloadFailed {
                        topic_id: id.get(),
                        error: format!("{e:#}"),
                    },
                };
                let _ = tx_c.send(ev).await;
            });
        }
        Action::Open => {
            let Some(id) = app.selected_topic_id() else {
                app.status = "no topic selected to open".to_string();
                return;
            };
            let url = format!(
                "{}/forum/viewtopic.php?t={}",
                cfg.base_url.trim_end_matches('/'),
                id.get()
            );
            app.status = format!("opening {url}…");
            let tx_c = tx.clone();
            tokio::task::spawn_blocking(move || {
                let ev = match launch_browser(&url) {
                    Ok(()) => TuiEvent::Status(format!("opened {url} in the system browser")),
                    Err(e) => {
                        let (prefix, msg) = classify_error(&format!("{e:#}"));
                        TuiEvent::Status(format!("{prefix} open failed: {msg}"))
                    }
                };
                let _ = tx_c.blocking_send(ev);
            });
        }
        Action::Magnet => {
            spawn_magnet_action(
                app,
                auth.clone(),
                tx.clone(),
                MagnetActionKind::Copy,
            );
        }
        Action::OpenMagnet => {
            spawn_magnet_action(
                app,
                auth.clone(),
                tx.clone(),
                MagnetActionKind::Open,
            );
        }
        Action::CycleSort => {
            if app.on_results_screen() {
                app.sort = next_sort(app.sort);
                if !app.results.is_empty() || !app.query.is_empty() || app.forum.is_some() {
                    app.searching = true;
                    app.status = format!("re-running with sort = {:?}…", app.sort).to_lowercase();
                    spawn_first_page(auth.clone(), app, tx.clone());
                }
            }
        }
        Action::ToggleOrder => {
            if app.on_results_screen() {
                app.order = match app.order {
                    crate::cli::OrderDir::Asc => crate::cli::OrderDir::Desc,
                    crate::cli::OrderDir::Desc => crate::cli::OrderDir::Asc,
                };
                if !app.results.is_empty() || !app.query.is_empty() || app.forum.is_some() {
                    app.searching = true;
                    app.status =
                        format!("re-running with order = {:?}…", app.order).to_lowercase();
                    spawn_first_page(auth.clone(), app, tx.clone());
                }
            }
        }
        Action::BrowseToggleFocus => {
            app.forum_browse_focus = match app.forum_browse_focus {
                PickerPane::Categories => PickerPane::Forums,
                PickerPane::Forums => PickerPane::Categories,
            };
        }
        Action::AlreadyAtRoot => {
            // Bare Esc on ForumBrowse is no-op so spamming Esc to back out
            // of nested screens can't accidentally exit the app. Tell the
            // user how to actually quit.
            app.status =
                "already at the forum browser — press q or Ctrl-C to quit"
                    .to_string();
        }
        Action::ReloadForumTree => {
            if app.forums_loading {
                app.status =
                    "forum tree reload already in progress…".to_string();
                return;
            }
            app.forums_loading = true;
            app.status = "reloading forum tree…".to_string();
            spawn_forum_fetch(auth.clone(), tx.clone());
        }
    }
}

/// User pressed Enter on a forum. Set the active forum filter, switch to
/// the Topics screen and start fetching its first page.
///
/// Container forums (`has_subforums = true`) are rejected early because
/// rutracker returns "Не найдено" for `tracker.php?f={container_id}`. The
/// cursor jumps to the first subforum so a follow-up Enter Just Works.
fn drill_into_forum(app: &mut App, auth: Arc<AuthenticatedClient>, tx: mpsc::Sender<TuiEvent>) {
    let Some(cats) = app.forums.as_ref() else {
        // Forum tree is still on the wire — without this the user gets a
        // dead Enter key and no idea why.
        app.status = "forum tree is still loading — please wait…".to_string();
        return;
    };
    let Some(cat) = cats.get(app.forum_browse_cat) else {
        app.status = "no category selected (pick one with Tab/←→)".to_string();
        return;
    };
    let Some(forum) = cat.forums.get(app.forum_browse_forum) else {
        app.status =
            "this category has no forums — pick a different category".to_string();
        return;
    };
    if forum.has_subforums {
        let parent_id = forum.id;
        let parent_name = forum.name.clone();
        let first_sub = cat
            .forums
            .iter()
            .position(|f| f.parent_forum == Some(parent_id));
        if let Some(idx) = first_sub {
            app.forum_browse_forum = idx;
            app.status = format!(
                "«{parent_name}» is a category-style forum — pick a subforum and press Enter"
            );
        } else {
            app.status = format!("«{parent_name}» has no subforums in the cached tree");
        }
        return;
    }
    app.forum = Some(forum.id);
    app.query = String::new();
    app.screen = Screen::Topics {
        forum_id: forum.id,
        forum_name: forum.name.clone(),
    };
    app.searching = true;
    app.status = format!("loading topics from forum {} «{}»…", forum.id, forum.name);
    spawn_first_page(auth, app, tx);
}

fn browse_step(app: &mut App, delta: i32) {
    let Some(cats) = app.forums.as_ref() else {
        return;
    };
    if cats.is_empty() {
        return;
    }
    match app.forum_browse_focus {
        PickerPane::Categories => {
            let new = (app.forum_browse_cat as i32 + delta).clamp(0, cats.len() as i32 - 1);
            app.forum_browse_cat = new as usize;
            app.forum_browse_forum = 0;
        }
        PickerPane::Forums => {
            let len = cats[app.forum_browse_cat].forums.len();
            if len == 0 {
                return;
            }
            let new = (app.forum_browse_forum as i32 + delta).clamp(0, len as i32 - 1);
            app.forum_browse_forum = new as usize;
        }
    }
}

fn next_sort(s: crate::cli::SortField) -> crate::cli::SortField {
    use crate::cli::SortField as S;
    match s {
        S::Registered => S::Title,
        S::Title => S::Downloads,
        S::Downloads => S::Size,
        S::Size => S::LastMessage,
        S::LastMessage => S::Seeds,
        S::Seeds => S::Leeches,
        S::Leeches => S::Registered,
    }
}

fn handle_mouse(
    me: MouseEvent,
    app: &mut App,
    auth: &Arc<AuthenticatedClient>,
    tx: &mpsc::Sender<TuiEvent>,
    preview_deadline: &mut Option<Instant>,
) {
    match me.kind {
        MouseEventKind::ScrollUp => match app.screen {
            Screen::ForumBrowse => browse_step(app, -3),
            _ => {
                move_selection(app, -3, preview_deadline);
            }
        },
        MouseEventKind::ScrollDown => match app.screen {
            Screen::ForumBrowse => browse_step(app, 3),
            _ => {
                move_selection(app, 3, preview_deadline);
                maybe_prefetch(app, auth, tx);
            }
        },
        MouseEventKind::Down(MouseButton::Left) => {
            let (col, row) = (me.column, me.row);

            if let Some(rect) = app.area_input {
                if rect_contains(rect, col, row) {
                    app.query_buffer = app.query.clone();
                    app.overlay = Overlay::EditQuery;
                    return;
                }
            }
            if app.screen == Screen::ForumBrowse {
                if let Some(rect) = app.area_browse_cats {
                    if rect_contains(rect, col, row) {
                        app.forum_browse_focus = PickerPane::Categories;
                        if let Some(idx) = list_row_index(rect, row, app.browse_cat_state.offset()) {
                            if let Some(cats) = app.forums.as_ref() {
                                if idx < cats.len() {
                                    app.forum_browse_cat = idx;
                                    app.forum_browse_forum = 0;
                                }
                            }
                        }
                        return;
                    }
                }
                if let Some(rect) = app.area_browse_forums {
                    if rect_contains(rect, col, row) {
                        app.forum_browse_focus = PickerPane::Forums;
                        if let Some(idx) = list_row_index(rect, row, app.browse_forum_state.offset())
                        {
                            let len = app
                                .forums
                                .as_ref()
                                .and_then(|c| c.get(app.forum_browse_cat))
                                .map(|c| c.forums.len())
                                .unwrap_or(0);
                            if idx < len {
                                app.forum_browse_forum = idx;
                            }
                        }
                    }
                }
                return;
            }
            // Topics / SearchResults
            if let Some(rect) = app.area_results {
                if rect_contains(rect, col, row) {
                    if let Some(idx) = list_row_index(rect, row, app.results_state.offset()) {
                        if idx < app.results.len() {
                            app.selected = idx;
                            // Same rule as keyboard nav: only schedule a
                            // preview fetch when the preview pane is open.
                            if app.preview_visible {
                                *preview_deadline =
                                    Some(Instant::now() + PREVIEW_DEBOUNCE);
                            }
                            maybe_prefetch(app, auth, tx);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn rect_contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

fn list_row_index(area: Rect, click_y: u16, offset: usize) -> Option<usize> {
    if click_y <= area.y || click_y + 1 >= area.y + area.height {
        return None;
    }
    let visible = (click_y - area.y - 1) as usize;
    Some(offset + visible)
}

fn move_selection(app: &mut App, delta: i32, preview_deadline: &mut Option<Instant>) {
    if app.results.is_empty() {
        return;
    }
    let len = app.results.len() as i32;
    let new = (app.selected as i32 + delta).clamp(0, len - 1);
    if new as usize != app.selected {
        app.selected = new as usize;
        // Only schedule a debounced preview fetch when the preview pane
        // is actually visible. Without this guard, scrolling the topic
        // list would silently fire `viewtopic.php` requests in the
        // background — wasted bandwidth for users who never open the
        // preview.
        if app.preview_visible {
            *preview_deadline = Some(Instant::now() + PREVIEW_DEBOUNCE);
        }
    }
}

fn maybe_prefetch(app: &mut App, auth: &Arc<AuthenticatedClient>, tx: &mpsc::Sender<TuiEvent>) {
    if app.searching {
        return;
    }
    if app.results.is_empty() {
        return;
    }
    if !app.has_more_pages() {
        // Tell the user once that they hit the end of the listing — earlier
        // versions just kept silent which read as a UI freeze.
        if app.selected + 1 >= app.results.len() && app.current_page > 0 {
            app.status = format!(
                "reached last page — {} {} loaded",
                app.results.len(),
                self::app::plural(app.results.len() as u64, "result", "results", "results")
            );
        }
        return;
    }
    if app.selected + PREFETCH_THRESHOLD >= app.results.len() {
        app.searching = true;
        app.status = format!(
            "loading page {} of {}…",
            app.current_page + 1,
            app.total_pages
        );
        spawn_next_page(auth.clone(), app, tx.clone());
    }
}

fn apply_event(ev: TuiEvent, app: &mut App) {
    match ev {
        TuiEvent::SearchStarted => {
            app.searching = true;
        }
        TuiEvent::PageDone {
            is_first,
            page,
            total,
            total_pages,
            mut results,
        } => {
            app.searching = false;
            app.current_page = page;
            app.total_pages = total_pages;
            if is_first {
                app.total_count = total;
                app.results = results;
                app.selected = 0;
            } else {
                app.results.append(&mut results);
            }
            // Empty result-set: explicit, actionable status. Previously the
            // status read like a successful "0 (showing 0, page 1/0)" which
            // the user couldn't tell apart from a parse error.
            if app.results.is_empty() {
                app.status = if app.query.is_empty() {
                    match app.forum {
                        Some(id) => format!(
                            "no topics in forum {id} — try a subforum or press / to search"
                        ),
                        None => "no results — try / to enter a query".to_string(),
                    }
                } else {
                    format!(
                        "no matches for {:?} — try a different query, broaden the forum, or press 's' to change sort",
                        app.query
                    )
                };
                return;
            }
            let total_word = self::app::plural(
                app.total_count as u64,
                "result",
                "results",
                "results",
            );
            let suffix = if app.has_more_pages() {
                ", more available"
            } else {
                " (last page)"
            };
            app.status = format!(
                "{total} {total_word} (showing {}, page {page}/{total_pages}){suffix}",
                app.results.len(),
            );
        }
        TuiEvent::SearchFailed(e) => {
            app.searching = false;
            let (prefix, msg) = classify_error(&e);
            app.status = if app.query.is_empty() {
                match app.forum {
                    Some(id) => format!("{prefix} failed to load forum {id}: {msg}"),
                    None => format!("{prefix} search failed: {msg}"),
                }
            } else {
                format!("{prefix} search for {:?} failed: {msg}", app.query)
            };
        }
        TuiEvent::PreviewDone(t) => {
            app.cache_preview(*t);
        }
        TuiEvent::PreviewFailed { topic_id, error } => {
            let (prefix, msg) = classify_error(&error);
            app.status = format!("{prefix} preview for topic {topic_id} failed: {msg}");
        }
        TuiEvent::ForumsLoaded(cats) => {
            app.forums_loading = false;
            let n = cats.len();
            let word = self::app::plural(n as u64, "category", "categories", "categories");
            app.status = format!(
                "{n} {word} — Enter on a forum to browse, / to search, ? for help"
            );
            app.forums = Some(cats);
        }
        TuiEvent::ForumsFailed(e) => {
            app.forums_loading = false;
            let (prefix, msg) = classify_error(&e);
            app.status = format!(
                "{prefix} forum tree failed: {msg} — press Ctrl-R to retry"
            );
        }
        TuiEvent::DownloadDone { topic_id, path, bytes } => {
            app.status =
                format!("downloaded topic {topic_id} → {path} ({bytes} bytes)");
        }
        TuiEvent::DownloadFailed { topic_id, error } => {
            let (prefix, msg) = classify_error(&error);
            app.status = format!("{prefix} download topic {topic_id} failed: {msg}");
        }
        TuiEvent::Status(s) => app.status = s,
        TuiEvent::MagnetDone { kind, topic_id, status } => {
            // Only clear the in-flight slot if it matches — otherwise the
            // user has moved on to a different topic and the late-arriving
            // result shouldn't unlock a different fetch.
            match kind {
                MagnetActionKind::Copy => {
                    if app.magnet_inflight.map(|t| t.get()) == Some(topic_id) {
                        app.magnet_inflight = None;
                    }
                }
                MagnetActionKind::Open => {
                    if app.magnet_open_inflight.map(|t| t.get()) == Some(topic_id) {
                        app.magnet_open_inflight = None;
                    }
                }
            }
            app.status = status;
        }
    }
}

fn spawn_first_page(auth: Arc<AuthenticatedClient>, app: &mut App, tx: mpsc::Sender<TuiEvent>) {
    app.results.clear();
    app.selected = 0;
    app.current_page = 0;
    app.total_pages = 0;
    app.total_count = 0;
    spawn_page(auth, app, tx, 1, true);
}

fn spawn_next_page(auth: Arc<AuthenticatedClient>, app: &App, tx: mpsc::Sender<TuiEvent>) {
    let page = app.current_page + 1;
    spawn_page(auth, app, tx, page, false);
}

fn spawn_page(
    auth: Arc<AuthenticatedClient>,
    app: &App,
    tx: mpsc::Sender<TuiEvent>,
    page: u32,
    is_first: bool,
) {
    // Empty query is fine when a forum is set: rutracker-api 0.2.1 issues
    // `tracker.php?f=<id>` and rutracker returns the topic listing.
    let query = app.query.clone();
    let sort = app.sort.into();
    let order = app.order.into();
    let forum = app.forum;
    tokio::spawn(async move {
        let _ = tx.send(TuiEvent::SearchStarted).await;
        let mut req = auth
            .search(query.as_str())
            .sort(sort)
            .order(order)
            .page(page);
        if let Some(f) = forum {
            req = req.forum(f);
        }
        let ev = match req.send().await {
            Ok(resp) => TuiEvent::PageDone {
                is_first,
                page,
                total: resp.total_count,
                total_pages: resp.total_pages,
                results: resp.results,
            },
            Err(e) => TuiEvent::SearchFailed(format!("{e:#}")),
        };
        let _ = tx.send(ev).await;
    });
}

fn spawn_preview(auth: Arc<AuthenticatedClient>, id: TopicId, tx: mpsc::Sender<TuiEvent>) {
    tokio::spawn(async move {
        let ev = match auth.get_topic(id).await {
            Ok(t) => TuiEvent::PreviewDone(Box::new(t)),
            Err(e) => TuiEvent::PreviewFailed {
                topic_id: id.get(),
                error: format!("{e:#}"),
            },
        };
        let _ = tx.send(ev).await;
    });
}

/// Resolve the magnet for `id` (cache or `get_magnet_link`) and finish via
/// the [`MagnetActionKind`]-specific sink (clipboard or system handler).
///
/// Both `m` and `M` shared 80 lines of identical "fetch → bail → sink"
/// scaffolding before this helper; the only meaningful difference is the
/// final step. Keeping them in one function avoids divergence in error
/// handling and the in-flight de-dup guards.
fn spawn_magnet_action(
    app: &mut App,
    auth: Arc<AuthenticatedClient>,
    tx: mpsc::Sender<TuiEvent>,
    kind: MagnetActionKind,
) {
    let Some(id) = app.selected_topic_id() else {
        app.status = match kind {
            MagnetActionKind::Copy => "no topic selected to copy magnet for".to_string(),
            MagnetActionKind::Open => "no topic selected to open via xdg-open".to_string(),
        };
        return;
    };
    let inflight = match kind {
        MagnetActionKind::Copy => app.magnet_inflight,
        MagnetActionKind::Open => app.magnet_open_inflight,
    };
    if inflight == Some(id) {
        app.status = match kind {
            MagnetActionKind::Copy => {
                format!("already copying magnet for topic {id} — please wait…")
            }
            MagnetActionKind::Open => {
                format!("already launching magnet for topic {id} — please wait…")
            }
        };
        return;
    }
    match kind {
        MagnetActionKind::Copy => app.magnet_inflight = Some(id),
        MagnetActionKind::Open => app.magnet_open_inflight = Some(id),
    }
    app.status = match kind {
        MagnetActionKind::Copy => format!("fetching magnet for topic {id}…"),
        MagnetActionKind::Open => format!("opening magnet for topic {id} via xdg-open…"),
    };
    let cached = app.preview_cache.get(&id.get()).and_then(|t| t.magnet.clone());

    tokio::spawn(async move {
        let send_done = |status: String| {
            let tx = tx.clone();
            async move {
                let _ = tx
                    .send(TuiEvent::MagnetDone { kind, topic_id: id.get(), status })
                    .await;
            }
        };

        let magnet = match cached {
            Some(m) => Some(m),
            None => match auth.get_magnet_link(id).await {
                Ok(m) => m,
                Err(e) => {
                    let (prefix, msg) = classify_error(&format!("{e:#}"));
                    let retry_key = match kind {
                        MagnetActionKind::Copy => "press 'm' to retry or 'd' for the .torrent",
                        MagnetActionKind::Open => "press 'M' to retry",
                    };
                    send_done(format!(
                        "{prefix} magnet fetch failed: {msg} — {retry_key}"
                    ))
                    .await;
                    return;
                }
            },
        };
        let Some(magnet) = magnet else {
            send_done(format!(
                "topic {id} has no magnet — try 'd' to download the .torrent instead"
            ))
            .await;
            return;
        };

        let status = match kind {
            MagnetActionKind::Copy => match clipboard::copy(&magnet).await {
                Ok(backend) => {
                    format!("magnet for topic {id} copied to clipboard via {backend}")
                }
                Err(e) => {
                    // Full backend dump → tracing log; status keeps a
                    // short line that points the user at alternatives.
                    tracing::warn!(error = %e, "clipboard write failed across all backends");
                    "[!] clipboard not available — press 'M' to open the magnet via system handler, or 'd' for the .torrent"
                        .to_string()
                }
            },
            MagnetActionKind::Open => {
                let result =
                    tokio::task::spawn_blocking(move || launch_browser(&magnet)).await;
                match result {
                    Ok(Ok(())) => {
                        format!("launched magnet for topic {id} via system handler")
                    }
                    Ok(Err(e)) => {
                        let (prefix, msg) = classify_error(&format!("{e:#}"));
                        format!("{prefix} could not open magnet for topic {id}: {msg}")
                    }
                    Err(e) => {
                        format!("[!] xdg-open task panicked while opening topic {id}: {e}")
                    }
                }
            }
        };
        send_done(status).await;
    });
}

fn spawn_forum_fetch(auth: Arc<AuthenticatedClient>, tx: mpsc::Sender<TuiEvent>) {
    tokio::spawn(async move {
        // `get_forum_tree` (vs. `get_forum_index`) merges tracker.php's
        // subforum hierarchy. Without it, container forums like 1716
        // (Зарубежный Metal) are reachable but query as empty topic lists.
        let ev: TuiEvent = match auth.get_forum_tree().await {
            Ok(cats) => TuiEvent::ForumsLoaded(cats),
            Err(e) => TuiEvent::ForumsFailed(format!("{e:#}")),
        };
        let _ = tx.send(ev).await;
    });
}

#[cfg(test)]
mod classify_tests {
    use super::{classify_kind, ErrorKind};

    #[track_caller]
    fn assert_kind(raw: &str, expected: ErrorKind) {
        assert_eq!(classify_kind(raw), expected, "mis-classified: {raw:?}");
    }

    #[test]
    fn maps_known_kinds() {
        assert_kind(
            "failed to spawn `xdg-open`: No such file or directory (os error 2)",
            ErrorKind::NoSystemHandler,
        );
        assert_kind("not authenticated — login required", ErrorKind::NotAuthenticated);
        assert_kind("HTTP error: connection refused", ErrorKind::Network);
        assert_kind("operation timed out", ErrorKind::Timeout);
        assert_kind("server returned status 429", ErrorKind::RateLimited);
        assert_kind("server returned status 403", ErrorKind::Forbidden);
        assert_kind("server returned status 503", ErrorKind::ServerError);
        assert_kind(
            "HTML parsing failed at search/parser.rs:row.title_link: missing data-topic_id",
            ErrorKind::Parse,
        );
        assert_kind("something nobody anticipated", ErrorKind::Other);
    }

    #[test]
    fn case_insensitive() {
        assert_kind("CONNECTION REFUSED", ErrorKind::Network);
        assert_kind("Timed Out", ErrorKind::Timeout);
    }

    #[test]
    fn no_system_handler_wins_over_other_substrings() {
        // ENOENT containing "connect" elsewhere should still classify as
        // missing handler, not network.
        assert_kind(
            "spawn failed for `xdg-open`: ENOENT (no such file or directory)",
            ErrorKind::NoSystemHandler,
        );
    }
}
