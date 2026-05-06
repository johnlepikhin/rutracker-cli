//! Rendering of [`super::app::App`] into the terminal.

use humansize::{BINARY, format_size};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap};

use super::app::{App, Overlay, PickerPane, Screen};

/// Below this width we collapse the two-column layouts (categories|forums,
/// results|preview) into a single column so 60-col tmux splits and SSH
/// sessions on narrow terminals stay usable. Otherwise long Cyrillic forum
/// names truncate so aggressively as to be unrecognisable.
///
/// Exposed to `super::mod` so the Enter-toggle handler can warn the user
/// up front if the pane won't actually render at the current width.
pub(super) const NARROW_BREAKPOINT: u16 = 80;

/// Braille-dot rotating glyph cycle. Animates the spinner in the status
/// bar at 10 fps (driven by the spinner tick in `mod.rs`). Each glyph is
/// one column wide and renders correctly in any UTF-8 monospace terminal.
const SPINNER_GLYPHS: [&str; 10] =
    ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// ASCII fallback for `--no-color` and dumb terminals where Unicode
/// braille may render as `?` boxes. Each glyph appears twice in the cycle
/// so the perceived rotation rate matches the braille spinner instead of
/// flickering at the raw 200 ms cadence.
const SPINNER_GLYPHS_ASCII: [&str; 8] = ["|", "|", "/", "/", "-", "-", "\\", "\\"];

pub fn render(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // input bar / location
            Constraint::Min(1),    // body
            Constraint::Length(1), // status
            Constraint::Length(1), // keybar
        ])
        .split(f.area());

    app.area_input = Some(chunks[0]);
    render_input_bar(f, chunks[0], app);

    // Reset hit-test rectangles each frame; only the visible widgets fill them.
    app.area_results = None;
    app.area_browse_cats = None;
    app.area_browse_forums = None;
    match app.screen.clone() {
        Screen::ForumBrowse => render_forum_browse(f, chunks[1], app),
        Screen::Topics { .. } | Screen::SearchResults => render_results_split(f, chunks[1], app),
    }

    render_status(f, chunks[2], app);
    render_keybar(f, chunks[3], app);

    if app.overlay == Overlay::Help {
        render_help(f, app);
    }
}

/// Hint colour that survives both dark and light terminals. `Color::Blue`
/// is bright enough on dark backgrounds and dark enough on light ones,
/// which `Color::DarkGray` (≈ #555 — fails WCAG 4.5:1 against a white
/// terminal background) is not.
fn hint_style(app: &App) -> Style {
    if app.no_color {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(Color::Blue)
    }
}

// ============================================================================
// Top input bar
// ============================================================================

fn render_input_bar(f: &mut Frame, area: Rect, app: &App) {
    let editing = app.overlay == Overlay::EditQuery;
    let title = match &app.screen {
        Screen::ForumBrowse => " forum browser — Enter to drill in ".to_string(),
        Screen::Topics { forum_id, forum_name } => {
            format!(" {forum_name} (forum {forum_id}) — Enter to preview ")
        }
        Screen::SearchResults => " search results — / to modify, Esc to back ".to_string(),
    };
    let mut spans = Vec::new();
    spans.push(Span::styled("Search: ", Style::default().add_modifier(Modifier::BOLD)));
    if editing {
        spans.push(Span::raw(format!("{}_", app.query_buffer)));
    } else if app.query.is_empty() {
        spans.push(Span::styled("(press / to type a query)", hint_style(app)));
    } else {
        spans.push(Span::raw(app.query.clone()));
    }
    spans.push(Span::raw("    "));
    spans.push(Span::styled(
        format!("sort: {:?} {:?}", app.sort, app.order).to_lowercase(),
        hint_style(app),
    ));
    spans.push(Span::raw("    "));
    spans.push(Span::styled(
        match app.forum {
            Some(id) => format!("forum: {id}"),
            None => "forum: any".to_string(),
        },
        hint_style(app),
    ));
    let p = Paragraph::new(Line::from(spans))
        .block(Block::default().borders(Borders::ALL).title(title));
    f.render_widget(p, area);
}

// ============================================================================
// ForumBrowse screen
// ============================================================================

fn render_forum_browse(f: &mut Frame, area: Rect, app: &mut App) {
    // On narrow terminals (< 80 cols, e.g. tmux splits) the 2-column split
    // makes both panes too cramped to read Cyrillic forum names. Drop to a
    // vertical stack: only the focused pane occupies the body, the other
    // is shown as a 3-line preview-style strip.
    let cols = if area.width < NARROW_BREAKPOINT {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(6), Constraint::Min(3)])
            .split(area)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(20), Constraint::Min(25)])
            .split(area)
    };
    app.area_browse_cats = Some(cols[0]);
    app.area_browse_forums = Some(cols[1]);

    let cats_focused = app.forum_browse_focus == PickerPane::Categories;
    let forums_focused = app.forum_browse_focus == PickerPane::Forums;

    let active_border = if app.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Cyan)
    };

    // Title carries the focus state textually too — border colour alone is
    // invisible in monochrome terminals or when --no-color is set.
    let cats_title = if cats_focused {
        " categories [active] "
    } else {
        " categories "
    };
    let forums_title = if forums_focused {
        " forums [active] "
    } else {
        " forums "
    };

    let cats_block = Block::default()
        .borders(Borders::ALL)
        .title(cats_title)
        .border_style(if cats_focused {
            active_border
        } else {
            Style::default()
        });
    let forums_block = Block::default()
        .borders(Borders::ALL)
        .title(forums_title)
        .border_style(if forums_focused {
            active_border
        } else {
            Style::default()
        });
    let cats_highlight = if cats_focused {
        Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else if app.no_color {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let forums_highlight = if forums_focused {
        Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else if app.no_color {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    match app.forums.as_ref() {
        None => {
            let p = Paragraph::new(Line::from(vec![
                Span::styled(
                    spinner_glyph(app),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(" loading forum tree from rutracker…"),
            ]))
            .block(cats_block);
            f.render_widget(p, cols[0]);
            let q = Paragraph::new(Span::styled(
                "(waiting for the categories list to land)",
                hint_style(app),
            ))
            .block(forums_block);
            f.render_widget(q, cols[1]);
        }
        Some(cats) => {
            let cat_items: Vec<ListItem> = cats
                .iter()
                .map(|c| ListItem::new(format!("{:>4}  {}", c.id, c.name)))
                .collect();
            app.browse_cat_state
                .select(Some(app.forum_browse_cat.min(cats.len().saturating_sub(1))));
            let list = List::new(cat_items)
                .block(cats_block)
                .highlight_style(cats_highlight)
                .highlight_symbol("▶ ");
            f.render_stateful_widget(list, cols[0], &mut app.browse_cat_state);

            let forum_items: Option<Vec<ListItem>> = cats.get(app.forum_browse_cat).map(|cat| {
                cat.forums
                    .iter()
                    .map(|fwd| {
                        // Containers render as bold "[+] name" headers
                        // (with a Unicode triangle when colour is on for
                        // density); subforums sit under them with a tree
                        // gutter. The textual "[+]" prefix stays visible in
                        // monochrome terminals and signals "not directly
                        // queryable" without relying on colour.
                        let line = if fwd.parent_forum.is_some() {
                            format!("{:>5}    └─ {}", fwd.id, fwd.name)
                        } else if fwd.has_subforums {
                            if app.no_color {
                                format!("{:>5}  [+] {}", fwd.id, fwd.name)
                            } else {
                                format!("{:>5}  ▾ {}", fwd.id, fwd.name)
                            }
                        } else {
                            format!("{:>5}  {}", fwd.id, fwd.name)
                        };
                        let style = if fwd.has_subforums {
                            Style::default().add_modifier(Modifier::BOLD)
                        } else if fwd.parent_forum.is_some() && !app.no_color {
                            Style::default().fg(Color::Gray)
                        } else {
                            Style::default()
                        };
                        ListItem::new(line).style(style)
                    })
                    .collect()
            });
            if let Some(items) = forum_items {
                if items.is_empty() {
                    app.browse_forum_state.select(None);
                    // Empty category: explicit message rather than a blank
                    // box that looks like a render glitch.
                    let p = Paragraph::new(Span::styled(
                        "(this category has no forums — pick another)",
                        hint_style(app),
                    ))
                    .block(forums_block);
                    f.render_widget(p, cols[1]);
                } else {
                    app.browse_forum_state
                        .select(Some(app.forum_browse_forum.min(items.len() - 1)));
                    let list = List::new(items)
                        .block(forums_block)
                        .highlight_style(forums_highlight)
                        .highlight_symbol("▶ ");
                    f.render_stateful_widget(list, cols[1], &mut app.browse_forum_state);
                }
            } else {
                f.render_widget(forums_block, cols[1]);
            }
        }
    }
}

// ============================================================================
// Topics / SearchResults screen — list + preview
// ============================================================================

fn render_results_split(f: &mut Frame, area: Rect, app: &mut App) {
    // Single-column when preview is closed (default) or the terminal is
    // too narrow to share the body. Keeping this logic in one place means
    // the same width budget is offered to long Cyrillic topic titles
    // whether the user is on a 80-col tmux pane or a wide xterm with
    // preview hidden.
    if !app.preview_visible || area.width < NARROW_BREAKPOINT {
        app.area_results = Some(area);
        render_results(f, area, app);
        return;
    }
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(40), Constraint::Min(30)])
        .split(area);
    app.area_results = Some(columns[0]);
    render_results(f, columns[0], app);
    render_preview(f, columns[1], app);
}

fn render_results(f: &mut Frame, area: Rect, app: &mut App) {
    let title = if app.results.is_empty() && !app.searching {
        " results ".to_string()
    } else {
        format!(" results {}/{} ", app.results.len(), app.total_count)
    };
    let items: Vec<ListItem> = if app.results.is_empty() && !app.searching {
        // Explicit placeholder row so the user can tell "0 results" apart
        // from "still loading" and "render glitch". Searching is handled
        // by the spinner glyph in the status bar.
        let hint = if app.query.is_empty() {
            match app.forum {
                Some(_) => "(no topics in this forum — try a subforum or press / to search)",
                None => "(no results — press / to enter a query)",
            }
        } else {
            "(no matches — try a different query, or 's'/'r' to change sort/order)"
        };
        vec![ListItem::new(Span::styled(hint, hint_style(app)))]
    } else {
        app.results
            .iter()
            .map(|r| {
                let size = format_size(r.size, BINARY);
                let seeds_color = if r.seeds <= 0 {
                    Color::Red
                } else if r.seeds < 5 {
                    Color::Yellow
                } else {
                    Color::Green
                };
                // Textual marker so colour-blind users and monochrome
                // terminals can still tell dead seeds apart from healthy
                // ones at a glance: "0!" / "3?" / "42 ".
                let seeds_marker = if r.seeds <= 0 {
                    "!"
                } else if r.seeds < 5 {
                    "?"
                } else {
                    " "
                };
                let seeds_style = if app.no_color {
                    Style::default()
                } else {
                    Style::default().fg(seeds_color)
                };
                let id_style = if app.no_color {
                    Style::default()
                } else {
                    Style::default().fg(Color::Cyan)
                };
                let line = Line::from(vec![
                    Span::styled(format!("{:<10}", r.id.get()), id_style),
                    Span::raw(" "),
                    Span::styled(format!("{:>4}{seeds_marker}", r.seeds), seeds_style),
                    Span::raw(" "),
                    Span::raw(format!("{size:>10}")),
                    Span::raw("  "),
                    Span::raw(r.title.clone()),
                ]);
                ListItem::new(line)
            })
            .collect()
    };
    if app.results.is_empty() {
        app.results_state.select(None);
    } else {
        app.results_state
            .select(Some(app.selected.min(app.results.len().saturating_sub(1))));
    }
    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title))
        .highlight_style(
            Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED),
        )
        .highlight_symbol("▶ ");
    f.render_stateful_widget(list, area, &mut app.results_state);
}

fn render_preview(f: &mut Frame, area: Rect, app: &App) {
    let block_title = match app.selected_topic_id() {
        Some(id) => format!(" topic {id} "),
        None => " preview ".to_string(),
    };
    let block = Block::default().borders(Borders::ALL).title(block_title);
    let label = hint_style(app);

    // Empty-list guard: don't render the "fetching…" spinner for a
    // selection that doesn't exist (e.g. the user toggled preview on after
    // clearing results). Otherwise the user sees a ghost spinner that
    // never resolves.
    if app.selected_summary().is_none() {
        let p = Paragraph::new(Span::styled(
            "(no topic selected — open the search overlay or pick a forum)",
            label,
        ))
        .block(block)
        .wrap(Wrap { trim: false });
        f.render_widget(p, area);
        return;
    }

    let mut lines: Vec<Line> = Vec::new();
    if let Some(s) = app.selected_summary() {
        lines.push(Line::from(vec![
            Span::styled("title:   ", label),
            Span::raw(s.title.clone()),
        ]));
        lines.push(Line::from(vec![
            Span::styled("size:    ", label),
            Span::raw(format_size(s.size, BINARY)),
        ]));
        lines.push(Line::from(vec![
            Span::styled("seeds:   ", label),
            Span::raw(s.seeds.to_string()),
            Span::raw("   leech: "),
            Span::raw(s.leeches.to_string()),
        ]));
        lines.push(Line::from(vec![
            Span::styled("category:", label),
            Span::raw(format!(" {}", s.category)),
        ]));
    }
    if let Some(t) = app.cached_preview() {
        if let Some(ref h) = t.info_hash {
            lines.push(Line::from(vec![
                Span::styled("hash:    ", label),
                Span::raw(h.to_string()),
            ]));
        }
        if let Some(ref m) = t.magnet {
            lines.push(Line::from(vec![
                Span::styled("magnet:  ", label),
                Span::raw(truncate_chars(m, 60)),
            ]));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "description (excerpt):",
            Style::default().add_modifier(Modifier::BOLD),
        )));
        for excerpt_line in description_excerpt(&t.description_html, 16).lines().take(16) {
            lines.push(Line::from(excerpt_line.to_string()));
        }
    } else if let Some(s) = app.selected_summary() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("{} fetching topic {} details…", spinner_glyph(app), s.id),
            label,
        )));
    }
    let p = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

// ============================================================================
// Status + keybar
// ============================================================================

fn render_status(f: &mut Frame, area: Rect, app: &App) {
    let prefix = if app.searching {
        format!("{} ", spinner_glyph(app))
    } else {
        "  ".to_string()
    };
    let p = Paragraph::new(format!("{prefix}{}", app.status));
    f.render_widget(p, area);
}

/// Pick the current spinner glyph from the cycle, keyed off wall-clock
/// time so independent paint events end up showing the same frame.
/// Falls back to ASCII when colour is disabled — in that mode the user is
/// likely on a terminal that may not render Unicode braille.
fn spinner_glyph(app: &App) -> &'static str {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    if app.no_color {
        let i = (now_ms / 200) as usize % SPINNER_GLYPHS_ASCII.len();
        SPINNER_GLYPHS_ASCII[i]
    } else {
        let i = (now_ms / 100) as usize % SPINNER_GLYPHS.len();
        SPINNER_GLYPHS[i]
    }
}

fn render_keybar(f: &mut Frame, area: Rect, app: &App) {
    let mut bits: Vec<Span> = Vec::new();
    let key_style = if app.no_color {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Cyan)
    };
    let push_key = |bits: &mut Vec<Span>, key: &str, label: &'static str| {
        bits.push(Span::styled(format!("{key} "), key_style));
        bits.push(Span::raw(format!("{label}  ")));
    };
    match app.screen {
        Screen::ForumBrowse => {
            push_key(&mut bits, "Enter", "open forum");
            push_key(&mut bits, "Tab", "switch pane");
            push_key(&mut bits, "/", "search");
            push_key(&mut bits, "Ctrl-R", "reload tree");
            push_key(&mut bits, "?", "help");
            push_key(&mut bits, "q", "quit");
        }
        Screen::Topics { .. } | Screen::SearchResults => {
            // Labels track preview state so the user can tell at a glance
            // what Enter/Esc will do next without opening Help.
            if app.preview_visible {
                push_key(&mut bits, "Enter", "close preview");
                push_key(&mut bits, "Esc", "close preview");
            } else {
                push_key(&mut bits, "Enter", "open preview");
                push_key(&mut bits, "Esc", "← back");
            }
            push_key(&mut bits, "/", "search");
            push_key(&mut bits, "d", "download");
            push_key(&mut bits, "o", "open");
            push_key(&mut bits, "m", "copy magnet");
            push_key(&mut bits, "M", "open magnet");
            push_key(&mut bits, "s", "cycle sort");
            push_key(&mut bits, "r", "toggle dir");
            push_key(&mut bits, "?", "help");
            push_key(&mut bits, "q", "quit");
        }
    }
    f.render_widget(Paragraph::new(Line::from(bits)), area);
}

// ============================================================================
// Help overlay
// ============================================================================

fn render_help(f: &mut Frame, app: &App) {
    let area = centred_rect(70, 80, f.area());
    f.render_widget(Clear, area);
    let header = if app.no_color {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(Color::Cyan)
    };
    let lines = vec![
        Line::from(Span::styled(
            "rutracker-cli tui — keymap",
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled("Forum browser (default screen):", header)),
        Line::from("  Up/Down/PgUp/PgDn  navigate the focused pane"),
        Line::from("  g / G              jump to top / bottom of pane"),
        Line::from("  Tab / Left / Right toggle focus between categories and forums"),
        Line::from("  Enter              drill into the selected forum"),
        Line::from("                     (containers ▾ are skipped to their first subforum)"),
        Line::from("  Ctrl-R / F5        reload the forum tree"),
        Line::from(""),
        Line::from(Span::styled("Topics / search results:", header)),
        Line::from("  Up/Down/PgUp/PgDn  navigate the result list"),
        Line::from("  g / G              jump to top / bottom"),
        Line::from("  Enter              toggle the preview pane (open / close)"),
        Line::from("  Esc / Backspace    close the preview pane (when it is open)"),
        Line::from("                     press again to return to the forum browser"),
        Line::from("  d                  download the selected .torrent into ./<id>.torrent"),
        Line::from("  o                  open the topic URL in the system browser"),
        Line::from("  m                  copy the magnet link to the clipboard"),
        Line::from("                     (uses wl-copy / xclip / xsel / arboard, in that order)"),
        Line::from("  M                  hand the magnet link to xdg-open (system torrent client)"),
        Line::from("  s                  cycle sort field (registered/title/seeds/…)"),
        Line::from("  r                  toggle sort direction (asc/desc)"),
        Line::from(""),
        Line::from(Span::styled("Convention:", header)),
        Line::from("  lowercase keys stay local (copy, sort, navigate);"),
        Line::from("  UPPERCASE keys hand the data to the operating system."),
        Line::from(""),
        Line::from(Span::styled("Search overlay (after pressing /):", header)),
        Line::from("  type / backspace   edit the query (Cyrillic OK)"),
        Line::from("  Enter              run the search — uses current forum filter if any"),
        Line::from("  Esc                cancel without running"),
        Line::from(""),
        Line::from(Span::styled("Anywhere:", header)),
        Line::from("  ?                  toggle this help"),
        Line::from("  q / Ctrl-C         quit"),
        Line::from("  Mouse: wheel scrolls, left-click selects a row / focuses a pane."),
        Line::from(""),
        Line::from(Span::styled("Status icons:", header)),
        Line::from("  [!]  error / blocking condition (network, auth, server)"),
        Line::from("  [~]  rate-limited — back off"),
        Line::from("  [?]  unexpected output (parser couldn't keep up)"),
    ];
    let p = Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" help "));
    f.render_widget(p, area);
}

fn centred_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

/// Strip HTML tags down to plain text and keep up to `max_lines` non-blank
/// lines. Cheap and good enough for a sidebar excerpt; the production parser
/// in rutracker-api leaves the HTML intact on purpose.
fn description_excerpt(html: &str, max_lines: usize) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(max_lines)
        .collect::<Vec<_>>()
        .join("\n")
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}
