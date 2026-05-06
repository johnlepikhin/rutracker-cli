//! Tiny stderr progress reporter for long-running CLI operations.
//!
//! Prints plain text lines to stderr when stderr is a TTY and the user has not
//! passed `--quiet`. Stays silent in pipelines and under `-q`, so it never
//! contaminates machine consumers.

use std::io::IsTerminal;

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    enabled: bool,
}

impl Progress {
    pub fn from_quiet(quiet: bool) -> Self {
        Self {
            enabled: !quiet && std::io::stderr().is_terminal(),
        }
    }

    pub fn say(&self, msg: impl AsRef<str>) {
        if self.enabled {
            eprintln!("{}", msg.as_ref());
        }
    }
}
