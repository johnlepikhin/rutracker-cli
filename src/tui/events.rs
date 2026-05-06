//! Keymap: translate `crossterm::event::KeyEvent` into [`Action`]s the main
//! loop dispatches against [`super::app::App`].

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::app::{App, Overlay, Screen};

#[derive(Debug)]
pub enum Action {
    Quit,
    EnterEditQuery,
    LeaveEditQuery,
    ApplyQuery,
    InsertChar(char),
    DeleteChar,
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
    /// Pressed Enter outside EditQuery — context-dependent (drill into
    /// forum, etc.).
    Confirm,
    /// Esc/Backspace from a results screen — go back to ForumBrowse.
    BackToForumBrowse,
    ToggleHelp,
    Download,
    Open,
    Magnet,
    /// Hand the magnet link to the OS via `xdg-open` (Linux) / `open`
    /// (macOS) / `cmd /C start` (Windows). On Linux this typically wakes a
    /// torrent client like qBittorrent or Transmission.
    OpenMagnet,
    CycleSort,
    ToggleOrder,
    /// Switch focus between the cats and forums panes in ForumBrowse.
    BrowseToggleFocus,
    /// Re-fetch the forum tree (Ctrl-R / F5). Useful after a transient
    /// network error or when the upstream catalogue changed during the
    /// session.
    ReloadForumTree,
    /// Pressed Esc on the ForumBrowse root screen. Drops a status hint
    /// instead of exiting — guards against accidental quit when the user
    /// reflexively spams Esc to back out of nested screens.
    AlreadyAtRoot,
}

pub fn map(key: KeyEvent, app: &App) -> Option<Action> {
    // Ctrl-C exits everywhere.
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return Some(Action::Quit);
    }
    // Ctrl-R / F5 reload the forum tree from any non-input mode.
    let reload_combo = (key.modifiers.contains(KeyModifiers::CONTROL)
        && key.code == KeyCode::Char('r'))
        || key.code == KeyCode::F(5);
    if reload_combo && app.overlay != Overlay::EditQuery {
        return Some(Action::ReloadForumTree);
    }
    match app.overlay {
        Overlay::EditQuery => map_edit_query(key),
        Overlay::Help => map_help(key),
        Overlay::None => match app.screen {
            Screen::ForumBrowse => map_forum_browse(key),
            Screen::Topics { .. } | Screen::SearchResults => map_results(key),
        },
    }
}

fn map_forum_browse(key: KeyEvent) -> Option<Action> {
    Some(match key.code {
        // ForumBrowse is the root screen: only `q` / Ctrl-C quits, never
        // bare Esc. Earlier versions mapped Esc → Quit which combined with
        // the two-level Esc on the results screen meant three quick Esc
        // presses could exit the app without warning. Bare Esc here is now
        // a no-op — see `Action::AlreadyAtRoot` below.
        KeyCode::Char('q') => Action::Quit,
        KeyCode::Esc => Action::AlreadyAtRoot,
        KeyCode::Char('/') => Action::EnterEditQuery,
        KeyCode::Up => Action::Up,
        KeyCode::Down => Action::Down,
        KeyCode::PageUp => Action::PageUp,
        KeyCode::PageDown => Action::PageDown,
        KeyCode::Char('g') => Action::Top,
        KeyCode::Char('G') => Action::Bottom,
        KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
            Action::BrowseToggleFocus
        }
        KeyCode::Enter => Action::Confirm,
        KeyCode::Char('?') => Action::ToggleHelp,
        _ => return None,
    })
}

fn map_results(key: KeyEvent) -> Option<Action> {
    Some(match key.code {
        KeyCode::Char('q') => Action::Quit,
        KeyCode::Esc | KeyCode::Backspace => Action::BackToForumBrowse,
        KeyCode::Char('/') => Action::EnterEditQuery,
        KeyCode::Up => Action::Up,
        KeyCode::Down => Action::Down,
        KeyCode::PageUp => Action::PageUp,
        KeyCode::PageDown => Action::PageDown,
        KeyCode::Char('g') => Action::Top,
        KeyCode::Char('G') => Action::Bottom,
        KeyCode::Char('d') => Action::Download,
        KeyCode::Char('o') => Action::Open,
        KeyCode::Char('m') => Action::Magnet,
        KeyCode::Char('M') => Action::OpenMagnet,
        KeyCode::Char('s') => Action::CycleSort,
        KeyCode::Char('r') => Action::ToggleOrder,
        KeyCode::Char('?') => Action::ToggleHelp,
        KeyCode::Enter => Action::Confirm,
        _ => return None,
    })
}

fn map_edit_query(key: KeyEvent) -> Option<Action> {
    Some(match key.code {
        KeyCode::Esc => Action::LeaveEditQuery,
        KeyCode::Enter => Action::ApplyQuery,
        KeyCode::Backspace => Action::DeleteChar,
        KeyCode::Char(c) => Action::InsertChar(c),
        _ => return None,
    })
}

fn map_help(key: KeyEvent) -> Option<Action> {
    Some(match key.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') => Action::ToggleHelp,
        _ => return None,
    })
}
