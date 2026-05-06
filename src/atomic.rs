//! Atomic file write helpers using the tmp+rename pattern.
//!
//! `std::fs::write` is not crash-safe: a failure mid-write can leave the
//! target file truncated/corrupted. These helpers write to a sibling tmp
//! file first and only `rename` once the bytes are durably flushed.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};

/// Write `contents` to `target` atomically (best effort): write to a sibling
/// `<target>.partial` first, then `rename` over `target`. On Unix the file is
/// created with mode `0o600` so secret material is never world-readable, even
/// if the writer crashes mid-rename.
///
/// On non-unix platforms permissions are inherited from the process umask.
pub fn write_secret(target: &Path, contents: &[u8]) -> Result<()> {
    write_inner(target, contents, true)
}

/// Same as [`write_secret`] but with default permissions (`0o644` on Unix).
pub fn write_atomic(target: &Path, contents: &[u8]) -> Result<()> {
    write_inner(target, contents, false)
}

fn write_inner(target: &Path, contents: &[u8], secret: bool) -> Result<()> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
    }
    let tmp = tmp_sibling(target);

    let mut f = open_for_write(&tmp, secret)
        .with_context(|| format!("failed to open {}", tmp.display()))?;
    if let Err(e) = f
        .write_all(contents)
        .and_then(|_| f.flush())
        .and_then(|_| f.sync_all())
    {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow::Error::new(e)
            .context(format!("failed to write {}", tmp.display())));
    }
    drop(f);

    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow::Error::new(e)
            .context(format!("failed to rename {} -> {}", tmp.display(), target.display())));
    }
    // fsync the parent directory so the rename is durable across power loss.
    // Best effort: if the directory can't be opened (Windows / weird FS), the
    // caller still has the bytes in place.
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            if let Ok(dir) = std::fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_for_write(path: &Path, secret: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mode = if secret { 0o600 } else { 0o644 };
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(path)
}

/// Non-Unix open: the `secret` bit is ignored and permissions inherit from
/// the process umask / NTFS ACL. Callers writing secrets on Windows should
/// place the file inside a directory whose ACLs already restrict access
/// (e.g. `%APPDATA%`), or document the limitation.
#[cfg(not(unix))]
fn open_for_write(path: &Path, _secret: bool) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}

fn tmp_sibling(target: &Path) -> std::path::PathBuf {
    let mut name = target
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_else(|| ".tmp".into());
    name.push(".partial");
    target.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_creates_file_and_cleans_partial() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("note.txt");
        write_atomic(&target, b"hello").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        // .partial sibling must not linger after success.
        assert!(!tmp_sibling(&target).exists());
    }

    #[test]
    fn write_atomic_creates_missing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested/sub/file.bin");
        write_atomic(&target, b"x").unwrap();
        assert!(target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn write_secret_uses_mode_600_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("secret.yaml");
        write_secret(&target, b"password: hunter2").unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_uses_mode_644_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("public.txt");
        write_atomic(&target, b"hi").unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
    }

    #[test]
    fn write_atomic_overwrites_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("rolling.txt");
        write_atomic(&target, b"v1").unwrap();
        write_atomic(&target, b"v2").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"v2");
    }
}
