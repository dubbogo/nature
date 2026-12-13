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

use crate::contracts::models::EngineKind;
use crate::kernel::routing::{EngineRouting, FallbackPolicy};

/// Environment variable that explicitly sets the data directory.
pub const ENV_DATA_DIR: &str = "NATURE_DATA_DIR";

/// Environment variable selecting the Chat Lane Engine (spec §2.2).
pub const ENV_ENGINE_CHAT: &str = "NATURE_ENGINE_CHAT";

/// Environment variable selecting the Task Lane Engine (spec §2.2).
pub const ENV_ENGINE_TASK: &str = "NATURE_ENGINE_TASK";

/// Environment variable selecting the Chat Lane fallback Engine; empty disables it.
pub const ENV_ENGINE_FALLBACK_CHAT: &str = "NATURE_ENGINE_FALLBACK_CHAT";

/// Environment variable selecting the Task Lane fallback Engine; empty disables it.
pub const ENV_ENGINE_FALLBACK_TASK: &str = "NATURE_ENGINE_FALLBACK_TASK";

/// Runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    data_dir: PathBuf,
    routing: EngineRouting,
    fallback: FallbackPolicy,
}

impl Config {
    /// Builds a configuration from the given data directory, with default engine routing.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            routing: EngineRouting::default(),
            fallback: FallbackPolicy::default(),
        }
    }

    /// Replaces the engine routing and fallback policy.
    pub fn with_engines(mut self, routing: EngineRouting, fallback: FallbackPolicy) -> Self {
        self.routing = routing;
        self.fallback = fallback;
        self
    }

    /// Loads the configuration from the environment.
    ///
    /// Uses `NATURE_DATA_DIR` when it is non-empty, otherwise falls back to
    /// [`default_data_dir`]. Engine routing comes from `NATURE_ENGINE_CHAT` /
    /// `NATURE_ENGINE_TASK`, and the optional fallbacks from `NATURE_ENGINE_FALLBACK_CHAT` /
    /// `NATURE_ENGINE_FALLBACK_TASK`.
    pub fn from_env() -> Result<Self, ConfigError> {
        let data_dir = match std::env::var(ENV_DATA_DIR) {
            Ok(value) if !value.trim().is_empty() => PathBuf::from(value),
            _ => default_data_dir()?,
        };
        let chat = std::env::var(ENV_ENGINE_CHAT).ok();
        let task = std::env::var(ENV_ENGINE_TASK).ok();
        let fallback_chat = std::env::var(ENV_ENGINE_FALLBACK_CHAT).ok();
        let fallback_task = std::env::var(ENV_ENGINE_FALLBACK_TASK).ok();
        let (routing, fallback) = engine_config_from_values(
            chat.as_deref(),
            task.as_deref(),
            fallback_chat.as_deref(),
            fallback_task.as_deref(),
        )?;
        Ok(Self {
            data_dir,
            routing,
            fallback,
        })
    }

    /// Data directory (Memory, Artifacts, Worktree and the database all live below it).
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// SQLite database path: `${data_dir}/nature.db`.
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("nature.db")
    }

    /// Engine id selected per Lane.
    pub fn routing(&self) -> &EngineRouting {
        &self.routing
    }

    /// Substitute Engine per Lane, when one is configured.
    pub fn fallback(&self) -> &FallbackPolicy {
        &self.fallback
    }
}

/// [`Config::from_env`]'s engine section with the environment injected, so the rules above can be
/// tested without mutating the process environment.
///
/// `None`, an empty value and a whitespace-only value all mean "not configured": routing falls
/// back to [`EngineRouting::default`], and a fallback Lane stays disabled. A value that is present
/// but malformed is an error instead of a silent default, because a typo in an engine id would
/// otherwise only surface when a Session is created.
pub fn engine_config_from_values(
    chat: Option<&str>,
    task: Option<&str>,
    fallback_chat: Option<&str>,
    fallback_task: Option<&str>,
) -> Result<(EngineRouting, FallbackPolicy), ConfigError> {
    let defaults = EngineRouting::default();
    let chat = parse_engine_id(ENV_ENGINE_CHAT, chat)?;
    let task = parse_engine_id(ENV_ENGINE_TASK, task)?;
    let routing = EngineRouting::new(
        chat.unwrap_or_else(|| defaults.chat().to_string()),
        task.unwrap_or_else(|| defaults.task().to_string()),
    );
    let fallback = FallbackPolicy::new(
        parse_engine_id(ENV_ENGINE_FALLBACK_CHAT, fallback_chat)?,
        parse_engine_id(ENV_ENGINE_FALLBACK_TASK, fallback_task)?,
    );
    Ok((routing, fallback))
}

/// Validates one optional engine id.
///
/// Returns `Ok(None)` when the value is absent or empty, and a [`ConfigError`] when it is present
/// but not `<acp|llm>:<name>`.
fn parse_engine_id(env: &'static str, value: Option<&str>) -> Result<Option<String>, ConfigError> {
    let Some(raw) = value.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };
    if EngineKind::from_id(raw).is_none() {
        return Err(ConfigError::InvalidEngineId {
            env,
            value: raw.to_string(),
        });
    }
    Ok(Some(raw.to_string()))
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
    /// An engine id does not follow `<acp|llm>:<name>`.
    #[error("{env} does not hold a valid engine id: {value}")]
    InvalidEngineId {
        /// Name of the environment variable that was rejected.
        env: &'static str,
        /// The rejected value, for the operator to recognise.
        value: String,
    },
}
