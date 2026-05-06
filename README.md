# rutracker-cli

A command-line client for [rutracker.org](https://rutracker.org), built on top of the
[`rutracker-api`](https://crates.io/crates/rutracker-api) crate.

The same operations -- forum search, topic-page metadata, official `api.rutracker.cc/v1/` batch lookups,
authenticated `.torrent` download, optional Transmission RPC integration -- are exposed three ways:

 * a non-interactive CLI suitable for scripting and pipelines;
 * an interactive TUI (`rutracker-cli tui`) that browses the forum tree and previews topics on demand;
 * a Model Context Protocol (MCP) server (`rutracker-cli mcp-serve`) so the binary doubles as a tool surface
   for LLM agents.

## Synopsis

```sh
# Search the forum, top three by seeders.
rutracker-cli search 'ubuntu 24.04' --limit 3

# Show full topic-page metadata.
rutracker-cli topic 5956108

# Download the .torrent and push it to a configured Transmission daemon.
rutracker-cli download 5956108 -D ~/torrents --send transmission

# Pipe ids into a follow-up batch lookup.
rutracker-cli search 'ubuntu 24.04' --ids-only --limit 5 \
    | xargs rutracker-cli info -o json

# Browse the forum tree interactively.
rutracker-cli tui

# Run as an MCP server on stdio.
rutracker-cli mcp-serve
```

## Installation

The shipping channel is `cargo install`:

```sh
cargo install --path .          # from a checkout
cargo install rutracker-cli     # from crates.io (when published)
```

The binary is self-contained; the only optional knob at compile time is the `socks` Cargo feature, which enables
`socks5://` / `socks5h://` proxy URLs by passing through to `rutracker-api/socks`:

```sh
cargo install --path . --features socks
```

A first-time setup that writes a `0600`-mode YAML config can be run interactively:

```sh
rutracker-cli config init
```

## Description

### Subcommands

The CLI follows the conventional UNIX division of labour: results go to standard output, progress and diagnostics to
standard error, exit codes report category of failure (`0` success, `1` generic, `2` not-found, `3` authentication,
`4` invalid argument).

```
rutracker-cli search   <query>      forum search (with filters and aliases)
rutracker-cli topic    <id>         topic-page metadata
rutracker-cli magnet   <id>         magnet link (optionally --copy to clipboard)
rutracker-cli open     <id>         print the topic URL or --browser launch it
rutracker-cli decode-magnet <uri>   parse a magnet URI offline (no network)
rutracker-cli download <id>         authenticate, fetch the .torrent atomically
rutracker-cli peers    <id>...      api-v1 peer-stats batch
rutracker-cli info     <id>...      api-v1 full-metadata batch
rutracker-cli hash     <id>...      api-v1 info-hash by topic id
rutracker-cli topic-id <hash>...    api-v1 topic id by info-hash
rutracker-cli status                health-check (login, api-v1, transmission, sandbox)
rutracker-cli tui                   interactive TUI: forum tree, search, preview, download
rutracker-cli config   {show|path|init}
rutracker-cli completions <shell>   bash | zsh | fish | elvish | powershell
rutracker-cli mcp-serve             run as an MCP server on stdio
```

Global options apply to every subcommand: `-c/--config <PATH>`, `--base-url <URL>`, `--proxy <URL>`,
`-o/--output <FORMAT>` (`text` | `json` | `csv` | `tsv`), `-v/--verbose`, `-q/--quiet`, `--no-color`.

### Search

```sh
rutracker-cli search 'flac' --forum 1530 --min-seeds 20 --since 2026-01-01
```

Pagination is hidden from the user. `--limit N` (default 50) caps the number of returned rows; the client fetches as
many backend pages as needed, where the server-side page size is fixed at 50. When any client-side filter
(`--min-seeds`, `--max-size`, `--since`) is active, a hard ceiling of 20 backend pages prevents runaway pagination on
queries that match nothing after filtering.

The forum currently rejects anonymous search and returns a login form, so `search` always authenticates first --
credentials must be configured (see `Configuration` below).

Other flags worth knowing:

 * `--sort <FIELD>` -- `registered | title | downloads | size | last-message | seeds (default) | leeches`.
 * `--order <DIR>` -- `asc | desc` (default `desc`).
 * `--forum <ID>` -- restrict to a subforum (the `f=<id>` query parameter). Forum ids that act as
   *containers* on rutracker (parent rubrics that hold sub-forums but no direct topics) return zero rows when
   queried directly. The TUI flags those entries with a bold `▾` glyph and routes Enter to the first child;
   from the CLI, browse `tui` once or pick a known leaf-forum id (e.g. `1719` for "Black (lossless)" inside
   the "Зарубежный Metal" container).
 * `--max-size <SIZE>` -- accepts `1.5GiB`, `500MB`, `2G`, etc.
 * `--ids-only` -- print only topic ids, one per line, for `xargs`-style pipelines.
 * `--total-only` -- single-page probe; print only the total result count.

A query may be prefixed with `:` to expand a saved alias defined under `aliases:` in the config.

### Topic, magnet, open

`topic` fetches and decodes the HTML topic page; output covers title, author, category breadcrumb, size, info-hash,
magnet URI, registration timestamp and moderation state. `magnet` returns just the magnet link; with `--copy` it
places the link on the system clipboard, probing `wl-copy` (Wayland) → `xclip` (X11) → `xsel` (X11 fallback) →
`arboard` (cross-platform last resort) and reporting the chosen backend on stderr. The native helpers daemonise
after stdin EOF so the selection survives even when the CLI exits, which is the failure mode `arboard` alone hits
on bare X11. `open` prints the canonical URL, or with `--browser` invokes the platform's URL handler (`xdg-open`
on Linux, `open` on macOS, `cmd /C start` on Windows).

### Download

```sh
rutracker-cli download 5956108 -O ~/torrents/ubuntu.torrent
rutracker-cli download 5956108 -D ~/torrents --send transmission
```

`download` authenticates, fetches the `.torrent` body, and writes it to disk atomically: bytes go to a sibling
`<target>.partial` file, the file is `fsync`-ed, then renamed over `<target>`, after which the parent directory is
fsynced for crash durability. The target is never half-written. The command refuses to overwrite an existing file
unless `--force` is given.

With `--send transmission` the freshly downloaded file is pushed to a Transmission daemon over JSON-RPC after writing
to disk, using the `clients.transmission` configuration block.

### api-v1 batch lookups

```sh
rutracker-cli info 5956108 4102218 -o json
rutracker-cli hash 5956108
```

`peers`, `info`, `hash` and `topic-id` are batch wrappers over `api.rutracker.cc/v1/`. Each call accepts up to 100
identifiers; missing entries are rendered explicitly as `not found` rows in text output. Note that the upstream
`peers` endpoint is currently disabled by rutracker -- the others are operational.

The default API base URL points at the live host (`https://api.rutracker.cc/v1/`); override via `api_v1_base` in the
config or by re-pointing the underlying library if you mirror it locally.

### Status

`rutracker-cli status` is a one-shot health-check meant for diagnosing setup before scripting against the binary.
It exercises four checks in order and prints a per-line verdict: the YAML config path it resolved, whether
`auth.username` / `auth.password` are populated and the login round-trip succeeds, whether `api_v1_base` answers,
and whether `clients.transmission` is configured (and reachable when so). It also reports `mcp.download_dir` so a
forgotten sandbox is caught before the model tries to use the `download` tool.

### Output formats

`text` is the default. The `search` table truncates the title column to terminal width when stdout is a TTY, and
prints the full title when piped. `json` is pretty-printed and stable, and is supported for **every** subcommand
that returns structured data (`search`, `topic`, `info`, `hash`, `topic-id`, `peers`, `decode-magnet`). `csv` and
`tsv` are RFC 4180-style and are only meaningful for `search` results; for single-record subcommands they fall
back to `text` so pipes do not blow up.

`NO_COLOR=1` and `--no-color` both disable ANSI styling; the output is plain by default when stdout is not a TTY.

### TUI

```sh
rutracker-cli tui
rutracker-cli tui --query 'ubuntu 24.04'
```

Interactive forum browser built on `ratatui`. The default screen splits the body into two panes -- categories on
the left, the forum tree of the selected category on the right; container forums (rubrics with sub-forums) render
in bold with a `▾` prefix and route Enter to the first child rather than producing the empty topic list rutracker
returns for them. Pressing Enter on a leaf forum drills into a paginated topic list (infinite scroll), and `/`
jumps to a search overlay that respects the current forum filter. Pressing Enter on a topic toggles the preview
pane; the preview is closed by default so scrolling does not fire a `viewtopic.php` request per row.

Key bindings (full list inside the help overlay, `?`):

```
Enter             open / close the topic preview
Esc / Backspace   close preview if open, otherwise back to the forum browser
                  (a third Esc on the forum browser is a no-op — only `q` quits)
/                 search overlay (Cyrillic OK; current forum filter is reused)
m                 copy magnet to clipboard (wl-copy / xclip / xsel / arboard)
M                 hand the magnet to xdg-open (system torrent client)
d                 download the .torrent into ./<id>.torrent
o                 open the topic URL in the system browser
s / r             cycle sort field / toggle sort direction
Ctrl-R / F5       reload the forum tree
?                 toggle the help overlay
q / Ctrl-C        quit
```

Naming convention inside the TUI: lowercase keys keep data local (`m` copies to clipboard, `d` writes a file);
uppercase keys hand it off to the operating system (`M` invokes the magnet handler).

Visual:

 * Below 80 columns the TUI collapses to a single-column layout so long Cyrillic forum names stay readable; a
   status hint warns when Enter is pressed in that mode and the preview pane cannot fit.
 * `--no-color`, `NO_COLOR=1`, and `TERM=dumb` are all honoured: spinner glyphs fall back from braille
   (`⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏`) to ASCII (`| / - \`), seed counts grow textual `!` / `?` markers next to the number, and
   container forums switch from `▾` to `[+]`.

Logging:

 * Tracing for the TUI session is redirected to `$XDG_CACHE_HOME/rutracker-cli/tui.log` (defaults to
   `~/.cache/rutracker-cli/tui.log`) so backend warnings do not write over the alt-screen. Tail this file when
   investigating TUI errors. If the file cannot be opened the TUI logs a single warning to stderr before
   entering the alt-screen and continues with stderr-based logging.

## Configuration

The default config path follows the XDG basedir spec on Unix --
`$XDG_CONFIG_HOME/rutracker-cli/config.yaml`, falling back to `$HOME/.config/rutracker-cli/config.yaml`. All fields
are optional; missing fields fall back to compiled-in defaults. Unknown YAML fields are rejected
(`#[serde(deny_unknown_fields)]`) so typos fail loudly.

```yaml
auth:
  username: alice
  password: secret              # see Environment for safer alternatives
base_url: https://rutracker.org
proxy: socks5h://127.0.0.1:9050 # requires --features socks
timeout_secs: 30                # capped at 120s in code
connect_timeout_secs: 10        # capped at 30s in code
user_agent: rutracker-cli/0.1.0
output: text
api_v1_base: https://api.rutracker.cc/v1/

aliases:
  metalcore: "(genre) metalcore -live"
  ubuntu:    "ubuntu 24.04 lts"

clients:
  transmission:
    url: http://localhost:9091/transmission/rpc
    username: admin
    password: hunter2

mcp:
  download_dir: /home/alice/torrents
```

`rutracker-cli config init` walks the user through the auth fields and writes the file with mode `0600` on Unix; pass
`--password-stdin` to read the password from a pipe in scripted contexts, and `--force` to overwrite an existing file.

## Environment

```
RUTRACKER_USER         Override config.auth.username.
RUTRACKER_PASS         Override config.auth.password (preferred over plaintext config).
RUTRACKER_BASE_URL     Override --base-url.
RUTRACKER_PROXY        Override --proxy.
NO_COLOR               Disable ANSI colours in output.
RUST_LOG               Replace the default tracing-subscriber filter (e.g. rutracker_api=debug).
TERM                   `TERM=dumb` is treated like `--no-color` (no ANSI styling, ASCII spinner).
WAYLAND_DISPLAY        Detected by `magnet --copy` and the TUI to prefer `wl-copy`.
DISPLAY                Detected by `magnet --copy` and the TUI to prefer `xclip` / `xsel`.
LANG, LC_*             Honoured by the standard library; output is UTF-8.
XDG_CONFIG_HOME, HOME  Used to resolve the default config path.
XDG_CACHE_HOME         Used to resolve the TUI session log location (defaults to `$HOME/.cache`).
```

## MCP server

```sh
rutracker-cli mcp-serve
```

Implements the Model Context Protocol on stdio. Capabilities advertised are `tools`, `resources`, `prompts`. Pairs
naturally with [Claude Code](https://docs.claude.com/en/docs/claude-code), IDE plugins, and other MCP-aware clients.

To register the binary with Claude Code after installation:

```sh
claude mcp add rutracker $(which rutracker-cli) mcp-serve -s user
```

### Tools

```
search                Forum search with the same filters as the CLI.
topic                 Topic-page metadata.
magnet                Magnet link for a topic.
peers                 api-v1 peer stats (batch up to 100).
info                  api-v1 full metadata (batch up to 100).
hash                  api-v1 info-hash by topic id (batch up to 100).
topic_id              api-v1 reverse lookup by info-hash (batch up to 100).
download              Save a .torrent inside a configured sandbox directory.
send_to_transmission  Push a .torrent to a configured Transmission daemon.
```

The `download` tool refuses to run unless `mcp.download_dir` is configured to an absolute, existing directory. The
path supplied by the model is joined onto the sandbox; the join is rejected if it contains `..` components or
absolute / device-prefix components, and the parent of the resolved path is canonicalised and verified to remain a
descendant of the canonical sandbox -- this catches symlinks inside the sandbox that point outside.

### Resources

```
rutracker://topic/{topic_id}/description    text/html
```

Resolves to the original-post HTML body of the topic. Useful when the model needs the full body text (release
notes, track lists, screenshot links) rather than just the summary metadata returned by the `topic` tool.

### Prompts

```
summarize_topic        Argument: topic_id. Asks the model to read the description resource and produce a
                       concise plain-language summary in the same language as the topic body.
find_quality_release   Argument: query. Asks the model to use the `search` tool to pick a well-seeded,
                       reasonably recent, complete-looking release that matches the query.
```

## Building and testing

The crate compiles cleanly under both default and `--features socks` builds, with `clippy` strict and the test suite
passing without network access:

```sh
cargo build
cargo build --features socks
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --features socks -- -D warnings
cargo test
```

Tests cover the pure-logic surfaces -- atomic-write semantics (tmp+rename, mode bits, partial cleanup), the MCP
sandbox path resolver (absolute / `..` / symlink-escape rejection), human-size and date parsers, alias expansion,
the error-classifier helper, the `WithId<T>` flatten wrapper -- without requiring a live rutracker session.

## Security notes

The configuration file may contain a plaintext password; on Unix the `config init` command writes it with mode
`0600`. Prefer the `RUTRACKER_PASS` environment variable to avoid storing the password on disk. On non-Unix
platforms, file permissions inherit from the process umask -- review the file's ACLs after creation.

The MCP `download` tool is sandboxed to `mcp.download_dir`; the CLI `download -O <PATH>` is intentionally not, since
the human user owns the invocation. The `proxy`, `base_url`, `api_v1_base`, and `clients.transmission.url` fields are
user-controlled and not validated against any allow-list -- the operator is trusted with their own configuration.

## Status and stability

The binary tracks `rutracker-api 0.2.x`; both crates should be considered subject to change while at major version
zero. The HTML parsers in the underlying library target the rutracker.org layout as observed in 2024-2026; any
upstream layout change may require a library update. The 0.2 series additionally parses
`/forum/tracker.php`'s `<select id="fs-main">` to surface the **full forum hierarchy** (rubric containers plus
their sub-forums) -- the TUI's `▾` markers and the CLI's "container yields zero rows" caveat both rely on this.

## License

Licensed under either of

 * Apache License, Version 2.0
 * MIT license

at your option.

## See also

 * [`rutracker-api`](https://crates.io/crates/rutracker-api) -- the Rust crate this binary is built on.
 * [`rmcp`](https://crates.io/crates/rmcp) -- the Rust SDK for the Model Context Protocol.
 * [`transmission`](https://transmissionbt.com/) -- reference torrent client; `--send transmission` targets its RPC.

This binary is an independent project and is not affiliated with rutracker.org.
