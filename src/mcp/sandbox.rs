//! Path validation for the MCP `download` tool.
//!
//! The MCP server is exposed to LLMs over stdio; the `download` tool writes
//! to the local filesystem. Without sandboxing, a crafted `output_path` would
//! let the model write anywhere the CLI process can. [`sandbox_path`] is the
//! single choke-point that enforces the sandbox.

use std::path::{Component, Path, PathBuf};

use crate::config::Config;

/// Resolve `requested` against the configured MCP `download_dir`, rejecting
/// any traversal attempt. The LLM can only write inside `download_dir`; if the
/// sandbox isn't configured, the tool refuses entirely.
///
/// Hardening:
/// - the sandbox dir must be absolute and canonicalisable (so symlinks-in-the-
///   middle of the sandbox path are resolved once);
/// - `requested` must be relative and `..`-free (cheap textual check);
/// - the joined path is canonicalised when its parent already exists, and the
///   result must remain a descendant of the canonical sandbox — this catches
///   symlinks inside the sandbox that point outside;
/// - on Windows-style verbatim/UNC prefixes (`\\?\`, `\\.\`) the request is
///   rejected because `is_absolute()` alone misses them.
pub(crate) fn sandbox_path(cfg: &Config, requested: &str) -> Result<PathBuf, String> {
    let sandbox = cfg
        .mcp
        .download_dir
        .as_ref()
        .ok_or_else(|| {
            "mcp.download_dir is not configured — set it in the config file before \
             calling the `download` tool, or use `send_to_transmission` instead"
                .to_string()
        })?;
    if !sandbox.is_absolute() {
        return Err(format!(
            "mcp.download_dir must be an absolute path (got {})",
            sandbox.display()
        ));
    }
    let sandbox_canon = sandbox
        .canonicalize()
        .map_err(|e| format!("mcp.download_dir is not accessible ({}): {e}", sandbox.display()))?;

    let req = Path::new(requested);
    if req.is_absolute() {
        return Err("output_path must be relative to mcp.download_dir".into());
    }
    for c in req.components() {
        match c {
            Component::ParentDir => {
                return Err("output_path must not contain `..` components".into());
            }
            Component::Prefix(_) | Component::RootDir => {
                return Err("output_path must not contain absolute or device prefixes".into());
            }
            _ => {}
        }
    }

    let joined = sandbox_canon.join(req);
    // Canonicalise the parent directory (which must already exist or be the
    // sandbox itself) and verify the final path stays inside the sandbox.
    // We cannot canonicalise `joined` directly because the file may not exist
    // yet — that's the whole point of `download`.
    let parent = joined.parent().unwrap_or(&sandbox_canon);
    let parent_canon = if parent.exists() {
        parent
            .canonicalize()
            .map_err(|e| format!("invalid output_path parent ({}): {e}", parent.display()))?
    } else {
        // Parent doesn't exist yet — we'll create it. Use the lexical
        // result, but fall back to the sandbox for the containment check.
        parent.to_path_buf()
    };
    if !parent_canon.starts_with(&sandbox_canon) {
        return Err("output_path resolves outside mcp.download_dir".into());
    }
    Ok(joined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::McpConfig;

    fn cfg_with_sandbox(dir: &Path) -> Config {
        Config {
            mcp: McpConfig {
                download_dir: Some(dir.to_path_buf()),
            },
            ..Config::default()
        }
    }

    #[test]
    fn sandbox_path_rejects_unconfigured() {
        let cfg = Config::default();
        let err = sandbox_path(&cfg, "foo.torrent").unwrap_err();
        assert!(err.contains("not configured"), "{err}");
    }

    #[test]
    fn sandbox_path_rejects_relative_sandbox() {
        let cfg = Config {
            mcp: McpConfig {
                download_dir: Some(PathBuf::from("rel/path")),
            },
            ..Config::default()
        };
        let err = sandbox_path(&cfg, "foo.torrent").unwrap_err();
        assert!(err.contains("absolute"), "{err}");
    }

    #[test]
    fn sandbox_path_accepts_relative_request() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = cfg_with_sandbox(dir.path());
        let p = sandbox_path(&cfg, "foo.torrent").unwrap();
        assert!(p.starts_with(dir.path().canonicalize().unwrap()));
    }

    #[test]
    fn sandbox_path_rejects_absolute_request() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = cfg_with_sandbox(dir.path());
        let err = sandbox_path(&cfg, "/etc/passwd").unwrap_err();
        assert!(err.contains("relative"), "{err}");
    }

    #[test]
    fn sandbox_path_rejects_parent_dir_components() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = cfg_with_sandbox(dir.path());
        let err = sandbox_path(&cfg, "../escape.torrent").unwrap_err();
        assert!(err.contains(".."), "{err}");
    }

    #[test]
    fn sandbox_path_allows_subdirectory() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = cfg_with_sandbox(dir.path());
        let p = sandbox_path(&cfg, "movies/2026/x.torrent").unwrap();
        assert!(p.starts_with(dir.path().canonicalize().unwrap()));
        assert!(p.ends_with("movies/2026/x.torrent"));
    }

    #[cfg(unix)]
    #[test]
    fn sandbox_path_rejects_symlink_escape() {
        // Construct: <sandbox>/escape -> /tmp.
        // Place a file under "<sandbox>/escape/foo" — sandbox_path must reject it
        // because the parent's canonical form leaves the sandbox.
        let dir = tempfile::tempdir().unwrap();
        let cfg = cfg_with_sandbox(dir.path());
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("escape")).unwrap();
        let err = sandbox_path(&cfg, "escape/foo.torrent").unwrap_err();
        assert!(err.contains("outside"), "{err}");
    }
}
