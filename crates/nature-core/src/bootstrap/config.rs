// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runtime configuration (spec §3.3).
//!
//! The **program directory** and the **runtime data directory** must be kept strictly apart:
//! the program can be rolled back or cleaned up, but long-lived user data must not disappear
//! with it. Phase 0 resolves the data directory only, and only from an environment variable or
//! the default value — config-file parsing waits until a phase that introduces TOML support
//! through `serde`, so no dependency is added ahead of time.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Environment variable that explicitly sets the data directory.
pub const ENV_DATA_DIR: &str = "NATURE_DATA_DIR";

/// Runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    data_dir: PathBuf,
}

impl Config {
    /// Builds a configuration from the given data directory.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    /// Loads the configuration from the environment.
    ///
    /// Uses `NATURE_DATA_DIR` when it is non-empty, otherwise falls back to
    /// [`default_data_dir`].
    pub fn from_env() -> Result<Self, ConfigError> {
        match std::env::var(ENV_DATA_DIR) {
            Ok(value) if !value.trim().is_empty() => Ok(Self::new(value)),
            _ => Ok(Self::new(default_data_dir()?)),
        }
    }

    /// Data directory (Memory, Artifacts, Worktree and the database all live below it).
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// SQLite database path: `${data_dir}/nature.db`.
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("nature.db")
    }
}

/// Default data directory: `~/.nature/workspace`.
///
/// Note that `workspace/` inside the repository is only a local development placeholder and is
/// **not** the production default.
pub fn default_data_dir() -> Result<PathBuf, ConfigError> {
    default_data_dir_from(
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
    )
}

/// [`default_data_dir`] with the environment injected, so the platform rules can be tested.
///
/// The order differs per platform, and so does what counts as absolute:
///
/// - Windows: `USERPROFILE` first. Git Bash exports `HOME=/c/Users/<name>`, which on Windows is
///   *not* an absolute path (no drive), so `HOME/.nature/workspace` would resolve against the
///   current drive instead of the user's profile.
/// - POSIX: `HOME` first; `USERPROFILE` is only a compatibility fallback for environments that
///   borrow the Windows variable.
///
/// A candidate that is present but not absolute is skipped rather than silently joined, so a
/// wrong `HOME` never turns the data directory into a path relative to the working directory.
pub fn default_data_dir_from(
    home: Option<&OsStr>,
    userprofile: Option<&OsStr>,
) -> Result<PathBuf, ConfigError> {
    let candidates: [(&'static str, Option<&OsStr>); 2] = if cfg!(windows) {
        [("USERPROFILE", userprofile), ("HOME", home)]
    } else {
        [("HOME", home), ("USERPROFILE", userprofile)]
    };

    let mut rejected: Option<(&'static str, String)> = None;
    for (env, value) in candidates {
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            continue;
        };
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Ok(path.join(".nature").join("workspace"));
        }
        rejected.get_or_insert((env, path.to_string_lossy().into_owned()));
    }

    match rejected {
        Some((env, path)) => Err(ConfigError::RelativeHome { env, path }),
        None => Err(ConfigError::NoHome),
    }
}

/// Configuration loading errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    /// Neither `HOME` nor `USERPROFILE` is set.
    #[error("cannot determine home directory: neither HOME nor USERPROFILE is set")]
    NoHome,
    /// A home variable is set but does not denote an absolute path.
    #[error("home directory from {env} is not an absolute path: {path}")]
    RelativeHome {
        /// Name of the environment variable that was rejected.
        env: &'static str,
        /// The rejected value, for the operator to recognise.
        path: String,
    },
}
