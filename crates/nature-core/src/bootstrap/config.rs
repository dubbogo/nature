// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runtime configuration (spec §3.3).
//!
//! The **program directory** and the **runtime data directory** must be kept strictly apart:
//! the program can be rolled back or cleaned up, but long-lived user data must not disappear
//! with it. Phase 0 resolves the data directory only, and only from an environment variable or
//! the default value — config-file parsing waits until a phase that introduces TOML support
//! through `serde`, so no dependency is added ahead of time.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// Environment variable holding the model-provider endpoint; unset means "no LLM Engine".
pub const ENV_LLM_BASE_URL: &str = "NATURE_LLM_BASE_URL";

/// Environment variable holding the model name for the provider endpoint.
pub const ENV_LLM_MODEL: &str = "NATURE_LLM_MODEL";

/// Environment variable holding the **name** of the variable that carries the API key.
pub const ENV_LLM_API_KEY_ENV: &str = "NATURE_LLM_API_KEY_ENV";

/// Prefix for named provider-dialect variables: `NATURE_LLM_<NAME>_PROVIDER`.
pub const ENV_LLM_PROVIDER: &str = "NATURE_LLM_PROVIDER";

/// Environment variable selecting the Task Lane model provider.
pub const ENV_LLM_TASK_BASE_URL: &str = "NATURE_LLM_TASK_BASE_URL";

/// Environment variable holding the Task Lane model name.
pub const ENV_LLM_TASK_MODEL: &str = "NATURE_LLM_TASK_MODEL";

/// Environment variable naming the variable that carries the Task Lane API key.
pub const ENV_LLM_TASK_API_KEY_ENV: &str = "NATURE_LLM_TASK_API_KEY_ENV";

/// Environment variable selecting the Task Lane provider dialect.
pub const ENV_LLM_TASK_PROVIDER: &str = "NATURE_LLM_TASK_PROVIDER";
/// Environment variable holding the HTTP bind address.
pub const ENV_SERVICE_BIND: &str = "NATURE_SERVICE_BIND";
/// Environment variable holding the graceful shutdown timeout in milliseconds.
pub const ENV_SERVICE_SHUTDOWN_TIMEOUT_MS: &str = "NATURE_SERVICE_SHUTDOWN_TIMEOUT_MS";

/// Runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    data_dir: PathBuf,
    routing: EngineRouting,
    fallback: FallbackPolicy,
    llms: BTreeMap<String, LlmSettings>,
    service: ServiceConfig,
}

/// Phase 7 service lifecycle configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    bind: SocketAddr,
    shutdown_timeout: Duration,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 8080)),
            shutdown_timeout: Duration::from_secs(10),
        }
    }
}

impl ServiceConfig {
    /// Creates a validated service configuration.
    pub fn new(bind: SocketAddr, shutdown_timeout: Duration) -> Result<Self, ConfigError> {
        if shutdown_timeout.is_zero() {
            return Err(ConfigError::InvalidServiceConfig {
                reason: "shutdown timeout must be greater than zero".to_string(),
            });
        }
        Ok(Self {
            bind,
            shutdown_timeout,
        })
    }

    /// Address the HTTP service binds.
    pub const fn bind(&self) -> SocketAddr {
        self.bind
    }

    /// Maximum time spent on graceful resource release.
    pub const fn shutdown_timeout(&self) -> Duration {
        self.shutdown_timeout
    }
}

/// Model-provider settings, as plain values.
///
/// Deliberately **not** the adapter's own configuration type: `bootstrap/config.rs` may not name
/// an adapter (spec §3.2 item 6), so it parses and validates the environment here and leaves
/// turning these values into an engine to `composition_root.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmSettings {
    /// Endpoint root, for example `https://api.openai.com/v1`.
    pub base_url: String,
    /// Model name.
    pub model: String,
    /// Name of the variable holding the API key, never the key itself.
    pub api_key_env: Option<String>,
    /// Provider dialect: `openai` or `openai-compatible`.
    pub provider: String,
}

impl Config {
    /// Builds a configuration from the given data directory, with default engine routing.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            routing: EngineRouting::default(),
            fallback: FallbackPolicy::default(),
            llms: BTreeMap::new(),
            service: ServiceConfig::default(),
        }
    }

    /// Configures the Chat Lane model-provider engine.
    ///
    /// A provider endpoint is opt-in: without it the runtime has no LLM Engine registered, which
    /// is honest for a build that was never given a model to call.
    pub fn with_llm(self, llm: LlmSettings) -> Self {
        self.with_named_llm("chat", llm)
    }

    /// Configures a named model-provider engine.
    pub fn with_named_llm(mut self, name: impl Into<String>, llm: LlmSettings) -> Self {
        let name = provider_name_or_default(&name.into()).to_string();
        if name == "chat" {
            self.apply_llm_chat_default();
        }
        self.llms.insert(name, llm);
        self.apply_llm_task_default();
        self.apply_llm_chat_default();
        self
    }

    /// Points a Chat Lane that was left at its default at the engine the provider registers.
    ///
    /// A provider is registered under its dialect id (`llm:openai-compatible` for a compatible
    /// endpoint), so the built-in default `llm:openai` would name an engine that does not exist and
    /// every Chat turn would fail with "not found". Only a Lane still holding the default is
    /// touched: an id the operator configured is never rewritten, because a wrong explicit id has
    /// to fail visibly instead of being quietly corrected.
    fn apply_llm_chat_default(&mut self) {
        if self.routing.chat() != EngineRouting::default().chat() {
            return;
        }
        let Some((name, settings)) = self.llms.get_key_value("chat") else {
            return;
        };
        self.routing =
            EngineRouting::new(settings.engine_id(name), self.routing.task().to_string());
    }

    /// Applies the Task Lane default to the built-in ACP agent id.
    fn apply_llm_task_default(&mut self) {
        if self.routing.task() != EngineRouting::default().task() {
            return;
        }
        let Some((name, settings)) = self.llms.get_key_value("task") else {
            return;
        };
        self.routing =
            EngineRouting::new(self.routing.chat().to_string(), settings.engine_id(name));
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
        let service = service_config_from_values(
            std::env::var(ENV_SERVICE_BIND).ok().as_deref(),
            std::env::var(ENV_SERVICE_SHUTDOWN_TIMEOUT_MS)
                .ok()
                .as_deref(),
        )?;
        let mut llms = BTreeMap::new();
        for (name, (base_url, model, api_key_env, provider)) in [
            (
                "chat",
                (
                    std::env::var(ENV_LLM_BASE_URL).ok(),
                    std::env::var(ENV_LLM_MODEL).ok(),
                    std::env::var(ENV_LLM_API_KEY_ENV).ok(),
                    std::env::var(ENV_LLM_PROVIDER).ok(),
                ),
            ),
            (
                "task",
                (
                    std::env::var(ENV_LLM_TASK_BASE_URL).ok(),
                    std::env::var(ENV_LLM_TASK_MODEL).ok(),
                    std::env::var(ENV_LLM_TASK_API_KEY_ENV).ok(),
                    std::env::var(ENV_LLM_TASK_PROVIDER).ok(),
                ),
            ),
        ] {
            let llm = llm_engine_from_values(
                base_url.as_deref(),
                model.as_deref(),
                api_key_env.as_deref(),
                provider.as_deref(),
            )?;
            if let Some(llm) = llm {
                llms.insert(name.to_string(), llm);
            }
        }

        // A configured provider is registered under its own dialect id, so the Chat Lane default
        // has to follow it (see `apply_llm_chat_default`). An explicitly configured id is only
        // respected, never rewritten.
        let chat = if chat.is_none() {
            llms.get("chat").map(|settings| settings.engine_id("chat"))
        } else {
            None
        };
        let task = if task.is_none() && llms.contains_key("task") {
            Some(llms["task"].engine_id("task"))
        } else {
            None
        };
        let routing = apply_llm_defaults(routing, chat, task);
        Ok(Self {
            data_dir,
            routing,
            fallback,
            llms,
            service,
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

    /// Named model-provider configurations, keyed by configuration name.
    pub fn llms(&self) -> &BTreeMap<String, LlmSettings> {
        &self.llms
    }

    /// Phase 7 service lifecycle settings.
    pub fn service(&self) -> &ServiceConfig {
        &self.service
    }
}

/// Parses service settings with the environment injected for deterministic tests.
pub fn service_config_from_values(
    bind: Option<&str>,
    shutdown_timeout_ms: Option<&str>,
) -> Result<ServiceConfig, ConfigError> {
    let bind = match bind.map(str::trim).filter(|value| !value.is_empty()) {
        None => ServiceConfig::default().bind(),
        Some(value) => value
            .parse()
            .map_err(|_| ConfigError::InvalidServiceConfig {
                reason: format!("{ENV_SERVICE_BIND} is not a valid socket address"),
            })?,
    };
    let timeout = match shutdown_timeout_ms
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None => ServiceConfig::default().shutdown_timeout(),
        Some(value) => {
            let millis: u64 = value
                .parse()
                .map_err(|_| ConfigError::InvalidServiceConfig {
                    reason: format!(
                        "{ENV_SERVICE_SHUTDOWN_TIMEOUT_MS} is not a non-negative integer"
                    ),
                })?;
            Duration::from_millis(millis)
        }
    };
    ServiceConfig::new(bind, timeout)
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

/// [`Config::from_env`]'s model-provider section with the environment injected.
///
/// Both the endpoint and the model must be present: an endpoint without a model (or the reverse)
/// is a half-configured provider that could only fail later, so it is rejected here instead of
/// registering an engine that cannot serve a single turn.
pub fn llm_engine_from_values(
    base_url: Option<&str>,
    model: Option<&str>,
    api_key_env: Option<&str>,
    provider: Option<&str>,
) -> Result<Option<LlmSettings>, ConfigError> {
    let base_url = base_url.map(str::trim).filter(|value| !value.is_empty());
    let model = model.map(str::trim).filter(|value| !value.is_empty());

    let configured = match (base_url, model) {
        (None, None) => return Ok(None),
        (Some(_), None) => {
            return Err(ConfigError::IncompleteLlmConfig {
                missing: ENV_LLM_MODEL,
            });
        }
        (None, Some(_)) => {
            return Err(ConfigError::IncompleteLlmConfig {
                missing: ENV_LLM_BASE_URL,
            });
        }
        (Some(base_url), Some(model)) => (base_url, model),
    };

    let provider = match provider.map(str::trim).filter(|value| !value.is_empty()) {
        None | Some("openai") => "openai",
        Some("openai-compatible") => "openai-compatible",
        Some(other) => {
            return Err(ConfigError::InvalidLlmProvider {
                value: other.to_string(),
            });
        }
    };

    Ok(Some(LlmSettings {
        base_url: configured.0.to_string(),
        model: configured.1.to_string(),
        api_key_env: api_key_env
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        provider: provider.to_string(),
    }))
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
    /// The model-provider endpoint and model were not given together.
    #[error("model-provider configuration is incomplete: {missing} is not set")]
    IncompleteLlmConfig {
        /// The environment variable that is missing.
        missing: &'static str,
    },
    /// `NATURE_LLM_PROVIDER` holds an unknown dialect.
    #[error("NATURE_LLM_PROVIDER must be `openai` or `openai-compatible`, found {value}")]
    InvalidLlmProvider {
        /// The rejected value.
        value: String,
    },
    /// Service lifecycle configuration is invalid.
    #[error("invalid service configuration: {reason}")]
    InvalidServiceConfig {
        /// Why the configuration was rejected.
        reason: String,
    },
}
/// LlmSettings needs an engine id without depending on the kernel type's full API.
impl LlmSettings {
    fn engine_id(&self, name: &str) -> String {
        format!(
            "{}:{name}",
            crate::kernel::routing::llm_engine_id(&self.provider)
        )
    }
}

/// Provider names become part of an engine id, so they cannot be empty.
fn provider_name_or_default(name: &str) -> &str {
    if name.trim().is_empty() { "chat" } else { name }
}

/// Applies provider-derived defaults without rewriting explicitly configured Lane ids.
fn apply_llm_defaults(
    mut routing: EngineRouting,
    chat: Option<String>,
    task: Option<String>,
) -> EngineRouting {
    if let Some(chat) = chat {
        routing = EngineRouting::new(chat, routing.task().to_string());
    }
    if let Some(task) = task {
        routing = EngineRouting::new(routing.chat().to_string(), task);
    }
    routing
}
