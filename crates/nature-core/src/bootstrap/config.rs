// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runtime configuration (spec §3.3).
//!
//! The **program directory** and the **runtime data directory** must be kept strictly apart:
//! the program can be rolled back or cleaned up, but long-lived user data must not disappear
//! with it. Phase 0 resolves the data directory only, and only from an environment variable or
//! the default value — config-file parsing waits until a phase that introduces TOML support
//! through `serde`, so no dependency is added ahead of time.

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
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
        .ok_or(ConfigError::NoHome { env: "HOME" })?;

    Ok(PathBuf::from(home).join(".nature").join("workspace"))
}

/// Configuration loading errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    /// The user home directory cannot be determined.
    #[error("cannot determine home directory: neither {env} nor USERPROFILE is set")]
    NoHome {
        /// Name of the preferred environment variable that was missing.
        env: &'static str,
    },
}
