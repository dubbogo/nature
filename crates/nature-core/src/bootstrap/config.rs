// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runtime configuration (spec §3.3).
//!
//! The **program directory** and the **runtime data directory** must be kept strictly apart:
//! the program can be rolled back or cleaned up, but long-lived user data must not disappear
//! with it. Phase 0 resolves the data directory only, and only from an environment variable or
//! the default value — config-file parsing waits until a phase that introduces TOML support
//! through `serde`, so no dependency is added ahead of time.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use thiserror::Error;

use crate::contracts::models::EngineKind;
use crate::contracts::notices::Urgency;
use crate::contracts::signals::{SignalSourceId, SignalSourceKind};
use crate::kernel::routing::{EngineRouting, FallbackPolicy};
use crate::runtime::quiet_gate::QuietGateConfig;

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
/// Environment variable naming the UTF-8 TOML file containing signal and quiet-gate settings.
pub const ENV_SIGNAL_SOURCES_FILE: &str = "NATURE_SIGNAL_SOURCES_FILE";

/// Runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    data_dir: PathBuf,
    routing: EngineRouting,
    fallback: FallbackPolicy,
    llms: BTreeMap<String, LlmSettings>,
    service: ServiceConfig,
    signal_sources: Vec<SignalSourceSettings>,
    signal_poll_interval: Duration,
    quiet_gate: QuietGateConfig,
}

/// Plain settings of one `[[signal_sources]]` entry; concrete adapters are built only by the
/// composition root.
#[derive(Clone, PartialEq, Eq)]
pub struct SignalSourceSettings {
    pub(crate) id: SignalSourceId,
    pub(crate) kind: SignalSourceKind,
    pub(crate) root: Option<String>,
    pub(crate) feed_url: Option<String>,
    pub(crate) max_files_per_poll: usize,
    pub(crate) max_file_bytes: u64,
    pub(crate) max_total_bytes: u64,
    pub(crate) max_dir_entries_per_poll: usize,
    pub(crate) max_depth: usize,
    pub(crate) max_body_bytes: usize,
    pub(crate) urgency: Urgency,
}

impl std::fmt::Debug for SignalSourceSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SignalSourceSettings")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl SignalSourceSettings {
    /// Creates directory settings with the RFC 0229 defaults; startup performs path validation.
    pub fn directory(id: &str, root: &str) -> Result<Self, ConfigError> {
        let id = validated_id(id)?;
        Ok(Self {
            id,
            kind: SignalSourceKind::Directory,
            root: Some(root.to_string()),
            feed_url: None,
            max_files_per_poll: 10_000,
            max_file_bytes: 1_048_576,
            max_total_bytes: 67_108_864,
            max_dir_entries_per_poll: 100_000,
            max_depth: 16,
            max_body_bytes: 1_048_576,
            urgency: Urgency::Normal,
        })
    }

    /// Creates feed settings with the RFC 0229 defaults; startup performs URL validation.
    pub fn feed(id: &str, feed_url: &str) -> Result<Self, ConfigError> {
        let id = validated_id(id)?;
        Ok(Self {
            id,
            kind: SignalSourceKind::Feed,
            root: None,
            feed_url: Some(feed_url.to_string()),
            max_files_per_poll: 10_000,
            max_file_bytes: 1_048_576,
            max_total_bytes: 67_108_864,
            max_dir_entries_per_poll: 100_000,
            max_depth: 16,
            max_body_bytes: 1_048_576,
            urgency: Urgency::Normal,
        })
    }

    /// Validated stable identifier.
    pub fn id(&self) -> &SignalSourceId {
        &self.id
    }

    /// Configured notice urgency.
    pub fn urgency(&self) -> Urgency {
        self.urgency
    }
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
            signal_sources: Vec::new(),
            signal_poll_interval: Duration::from_secs(300),
            quiet_gate: QuietGateConfig::default(),
        }
    }

    /// Replaces the signal source list after validating identifiers and uniqueness.
    pub fn with_signal_sources(
        mut self,
        sources: Vec<SignalSourceSettings>,
    ) -> Result<Self, ConfigError> {
        validate_unique_sources(&sources)?;
        self.signal_sources = sources;
        Ok(self)
    }

    /// Replaces the quiet-gate configuration after fail-closed validation.
    pub fn with_quiet_gate(mut self, quiet_gate: QuietGateConfig) -> Result<Self, ConfigError> {
        quiet_gate.validate().map_err(notice_config_error)?;
        self.quiet_gate = quiet_gate;
        Ok(self)
    }

    /// Parses the strict signal-source and quiet-gate configuration surfaces.
    pub fn with_signal_sources_toml(mut self, input: &str) -> Result<Self, ConfigError> {
        self.signal_sources = signal_sources_from_toml(input)?;
        self.quiet_gate = quiet_gate_from_toml(input)?;
        Ok(self)
    }

    /// Sets the global watcher interval; `SignalWatcher` enforces its ten-second minimum.
    pub fn with_signal_poll_interval(mut self, poll_interval: Duration) -> Self {
        self.signal_poll_interval = poll_interval;
        self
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
        let (signal_sources, quiet_gate) =
            signal_config_from_file(std::env::var_os(ENV_SIGNAL_SOURCES_FILE).as_deref())?;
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
            signal_sources,
            signal_poll_interval: Duration::from_secs(300),
            quiet_gate,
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

    /// Configured external signal sources.
    pub fn signal_sources(&self) -> &[SignalSourceSettings] {
        &self.signal_sources
    }

    /// Global interval shared by all signal source tasks.
    pub fn signal_poll_interval(&self) -> Duration {
        self.signal_poll_interval
    }

    /// Validated Phase 20 quiet-gate configuration.
    pub fn quiet_gate(&self) -> &QuietGateConfig {
        &self.quiet_gate
    }
}

#[derive(Debug)]
enum RawValue {
    String(String),
    Integer(u64),
}

type RawEntry = BTreeMap<String, RawValue>;

/// Parses the deliberately small TOML surface without adding a TOML dependency to Phase 19.
/// Basic and literal single-line strings, decimal integers, comments and array tables are
/// accepted; every other table or value form is rejected instead of being silently ignored.
pub fn signal_sources_from_toml(input: &str) -> Result<Vec<SignalSourceSettings>, ConfigError> {
    let mut entries = Vec::new();
    let mut current: Option<(RawEntry, Option<(String, String)>)> = None;
    let mut in_quiet_gate = false;
    for original in input.lines() {
        let line = strip_comment(original).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[signal_sources]]" {
            if let Some(entry) = current.take() {
                entries.push(entry);
            }
            current = Some((RawEntry::new(), None));
            in_quiet_gate = false;
            continue;
        }
        if line == "[quiet_gate]" || line == "[quiet_gate.quiet_hours]" {
            if let Some(entry) = current.take() {
                entries.push(entry);
            }
            in_quiet_gate = true;
            continue;
        }
        if line.starts_with('[') {
            return Err(source_error("<unknown>", "table", "unsupported table"));
        }
        if in_quiet_gate {
            continue;
        }
        let Some((entry, deferred_error)) = current.as_mut() else {
            return Err(source_error(
                "<unknown>",
                "table",
                "fields must follow a [[signal_sources]] header",
            ));
        };
        let Some((key, value)) = line.split_once('=') else {
            defer_entry_error(deferred_error, "entry", "expected field = value");
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            defer_entry_error(deferred_error, "field", "invalid field name");
            continue;
        }
        if entry.contains_key(key) {
            defer_entry_error(deferred_error, key, "duplicate field");
            continue;
        }
        let Some(value) = parse_raw_value(value.trim()) else {
            defer_entry_error(deferred_error, key, "invalid value type or syntax");
            continue;
        };
        entry.insert(key.to_string(), value);
    }
    if let Some(entry) = current {
        entries.push(entry);
    }
    let sources = entries
        .iter()
        .map(|(entry, deferred_error)| {
            if let Some((field, reason)) = deferred_error {
                return Err(source_error(entry_id(entry), field, reason));
            }
            settings_from_raw(entry)
        })
        .collect::<Result<Vec<_>, _>>()?;
    validate_unique_sources(&sources)?;
    Ok(sources)
}

fn defer_entry_error(error: &mut Option<(String, String)>, field: &str, reason: &str) {
    if error.is_none() {
        *error = Some((field.to_string(), reason.to_string()));
    }
}

fn signal_sources_from_file(
    path: Option<&OsStr>,
) -> Result<Vec<SignalSourceSettings>, ConfigError> {
    signal_config_from_file(path).map(|(sources, _)| sources)
}

fn signal_config_from_file(
    path: Option<&OsStr>,
) -> Result<(Vec<SignalSourceSettings>, QuietGateConfig), ConfigError> {
    let Some(path) = path else {
        return Ok((Vec::new(), QuietGateConfig::default()));
    };
    let bytes = std::fs::read(path).map_err(|_| ConfigError::InvalidSignalSourceFile {
        reason: "file cannot be read",
    })?;
    let input = String::from_utf8(bytes).map_err(|_| ConfigError::InvalidSignalSourceFile {
        reason: "file must be UTF-8",
    })?;
    Ok((
        signal_sources_from_toml(&input)?,
        quiet_gate_from_toml(&input)?,
    ))
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, character) {
            (Some('"'), '\\') => escaped = true,
            (Some(active), current) if active == current => quote = None,
            (None, '"' | '\'') => quote = Some(character),
            (None, '#') => return &line[..index],
            _ => {}
        }
    }
    line
}

fn parse_raw_value(value: &str) -> Option<RawValue> {
    if value.starts_with('"') {
        return parse_basic_string(value).map(RawValue::String);
    }
    if value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2 {
        let inner = &value[1..value.len() - 1];
        if !inner.contains('\'') && !inner.contains(['\n', '\r']) {
            return Some(RawValue::String(inner.to_string()));
        }
        return None;
    }
    if (value.len() > 1 && value.starts_with('0'))
        || value.starts_with('_')
        || value.ends_with('_')
        || value.contains("__")
        || value
            .split('_')
            .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let digits = value.replace('_', "");
    digits.parse().ok().map(RawValue::Integer)
}

fn parse_basic_string(value: &str) -> Option<String> {
    let mut normalised = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            if character == '\u{7f}' {
                return None;
            }
            normalised.push(character);
            continue;
        }
        match characters.next() {
            Some('U') => {
                let digits = characters.by_ref().take(8).collect::<String>();
                if digits.len() != 8 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return None;
                }
                let scalar = u32::from_str_radix(&digits, 16).ok()?;
                if scalar <= 0xffff {
                    if (0xd800..=0xdfff).contains(&scalar) {
                        return None;
                    }
                    normalised.push_str(&format!("\\u{scalar:04x}"));
                } else if scalar <= 0x10ffff {
                    let supplementary = scalar - 0x10000;
                    let high = 0xd800 + (supplementary >> 10);
                    let low = 0xdc00 + (supplementary & 0x3ff);
                    normalised.push_str(&format!("\\u{high:04x}\\u{low:04x}"));
                } else {
                    return None;
                }
            }
            Some('u') => {
                let digits = characters.by_ref().take(4).collect::<String>();
                if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return None;
                }
                let scalar = u32::from_str_radix(&digits, 16).ok()?;
                if (0xd800..=0xdfff).contains(&scalar) {
                    return None;
                }
                normalised.push_str("\\u");
                normalised.push_str(&digits);
            }
            Some('/') => return None,
            Some(escaped) => {
                normalised.push('\\');
                normalised.push(escaped);
            }
            None => normalised.push('\\'),
        }
    }
    serde_json::from_str(&normalised).ok()
}

fn settings_from_raw(entry: &RawEntry) -> Result<SignalSourceSettings, ConfigError> {
    let id = match entry.get("id") {
        Some(RawValue::String(id)) => validated_id(id)?,
        Some(_) => return Err(source_error("<invalid>", "id", "must be a string")),
        None => return Err(source_error("<unknown>", "id", "required field is missing")),
    };
    let label = id.as_str();
    let kind = match required_string(entry, "kind", label)? {
        "directory" => SignalSourceKind::Directory,
        "feed" => SignalSourceKind::Feed,
        _ => return Err(source_error(label, "kind", "must be directory or feed")),
    };
    let common = ["id", "kind"];
    let directory = [
        "root",
        "max_files_per_poll",
        "max_file_bytes",
        "max_total_bytes",
        "max_dir_entries_per_poll",
        "max_depth",
    ];
    let feed = ["feed_url", "max_body_bytes"];
    let mut allowed_fields = common.to_vec();
    allowed_fields.extend_from_slice(match kind {
        SignalSourceKind::Directory => &directory,
        SignalSourceKind::Feed => &feed,
    });
    allowed_fields.push("urgency");
    allowed_fields.sort_unstable();
    for field in entry.keys() {
        if allowed_fields.binary_search(&field.as_str()).is_err() {
            return Err(source_error(label, field, "unknown or inapplicable field"));
        }
    }
    let mut settings = match kind {
        SignalSourceKind::Directory => {
            SignalSourceSettings::directory(label, required_string(entry, "root", label)?)?
        }
        SignalSourceKind::Feed => {
            SignalSourceSettings::feed(label, required_string(entry, "feed_url", label)?)?
        }
    };
    settings.max_files_per_poll = optional_integer(entry, "max_files_per_poll", label)?
        .unwrap_or(settings.max_files_per_poll as u64)
        .try_into()
        .map_err(|_| source_error(label, "max_files_per_poll", "value is too large"))?;
    settings.max_file_bytes =
        optional_integer(entry, "max_file_bytes", label)?.unwrap_or(settings.max_file_bytes);
    settings.max_total_bytes =
        optional_integer(entry, "max_total_bytes", label)?.unwrap_or(settings.max_total_bytes);
    settings.max_dir_entries_per_poll = optional_integer(entry, "max_dir_entries_per_poll", label)?
        .unwrap_or(settings.max_dir_entries_per_poll as u64)
        .try_into()
        .map_err(|_| source_error(label, "max_dir_entries_per_poll", "value is too large"))?;
    settings.max_depth = optional_integer(entry, "max_depth", label)?
        .unwrap_or(settings.max_depth as u64)
        .try_into()
        .map_err(|_| source_error(label, "max_depth", "value is too large"))?;
    settings.max_body_bytes = optional_integer(entry, "max_body_bytes", label)?
        .unwrap_or(settings.max_body_bytes as u64)
        .try_into()
        .map_err(|_| source_error(label, "max_body_bytes", "value is too large"))?;
    for (field, value) in [
        ("max_files_per_poll", settings.max_files_per_poll as u64),
        ("max_file_bytes", settings.max_file_bytes),
        ("max_total_bytes", settings.max_total_bytes),
        (
            "max_dir_entries_per_poll",
            settings.max_dir_entries_per_poll as u64,
        ),
        ("max_depth", settings.max_depth as u64),
        ("max_body_bytes", settings.max_body_bytes as u64),
    ] {
        if value == 0 {
            return Err(source_error(label, field, "must be a positive integer"));
        }
    }
    if settings.max_depth > 64 {
        return Err(source_error(label, "max_depth", "must be within 1..=64"));
    }
    settings.urgency = match optional_string(entry, "urgency", label)? {
        Some("normal") => Urgency::Normal,
        Some("urgent") => Urgency::Urgent,
        Some(_) => return Err(source_error(label, "urgency", "must be normal or urgent")),
        None => Urgency::Normal,
    };
    Ok(settings)
}

fn required_string<'a>(entry: &'a RawEntry, field: &str, id: &str) -> Result<&'a str, ConfigError> {
    match entry.get(field) {
        Some(RawValue::String(value)) => Ok(value),
        Some(_) => Err(source_error(id, field, "must be a string")),
        None => Err(source_error(id, field, "required field is missing")),
    }
}

fn optional_integer(entry: &RawEntry, field: &str, id: &str) -> Result<Option<u64>, ConfigError> {
    match entry.get(field) {
        Some(RawValue::Integer(value)) => Ok(Some(*value)),
        Some(_) => Err(source_error(id, field, "must be a positive integer")),
        None => Ok(None),
    }
}

fn optional_string<'a>(
    entry: &'a RawEntry,
    field: &str,
    id: &str,
) -> Result<Option<&'a str>, ConfigError> {
    match entry.get(field) {
        Some(RawValue::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(source_error(id, field, "must be a string")),
        None => Ok(None),
    }
}

/// Parses the deliberately small RFC 0246 TOML surface without adding a TOML dependency.
pub fn quiet_gate_from_toml(input: &str) -> Result<QuietGateConfig, ConfigError> {
    let mut integer_values = BTreeMap::new();
    let mut string_values = BTreeMap::new();
    let mut current_section = String::new();
    for original in input.lines() {
        let line = strip_comment(original).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[quiet_gate]" || line == "[quiet_gate.quiet_hours]" {
            current_section = line
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string();
            continue;
        }
        if line == "[[signal_sources]]" {
            current_section = "signal_sources".to_string();
            continue;
        }
        if line.starts_with('[') {
            return Err(quiet_gate_error(
                "table",
                "only quiet_gate tables are supported",
            ));
        }
        if current_section.is_empty() {
            return Err(quiet_gate_error(
                "table",
                "fields must follow a quiet_gate table",
            ));
        }
        if current_section == "signal_sources" {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(quiet_gate_error("entry", "expected field = value"));
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(quiet_gate_error("field", "invalid field name"));
        }
        let full_key = format!("{current_section}.{key}");
        let expects_integer = matches!(
            full_key.as_str(),
            "quiet_gate.normal_delta"
                | "quiet_gate.urgent_delta"
                | "quiet_gate.ignore_penalty"
                | "quiet_gate.min_delta"
                | "quiet_gate.threshold"
                | "quiet_gate.salience_cap"
                | "quiet_gate.cooldown_secs"
                | "quiet_gate.daily_quota"
        );
        let expects_string = matches!(
            full_key.as_str(),
            "quiet_gate.quiet_hours.start"
                | "quiet_gate.quiet_hours.end"
                | "quiet_gate.quiet_hours.utc_offset"
        );
        if !expects_integer && !expects_string {
            return Err(quiet_gate_error("field", "unknown field"));
        }
        if integer_values.contains_key(&full_key) || string_values.contains_key(&full_key) {
            return Err(quiet_gate_error("field", "duplicate field"));
        }
        match parse_raw_value(value.trim()) {
            Some(RawValue::Integer(number)) if expects_integer => {
                integer_values.insert(full_key, number);
            }
            Some(RawValue::String(text)) if expects_string => {
                string_values.insert(full_key, text);
            }
            _ => return Err(quiet_gate_error("value", "invalid value type or syntax")),
        }
    }

    let mut config = QuietGateConfig::default();
    for (field, target) in [
        ("normal_delta", &mut config.normal_delta),
        ("urgent_delta", &mut config.urgent_delta),
        ("ignore_penalty", &mut config.ignore_penalty),
        ("min_delta", &mut config.min_delta),
        ("threshold", &mut config.threshold),
        ("salience_cap", &mut config.salience_cap),
    ] {
        if let Some(value) = integer_values.get(format!("quiet_gate.{field}").as_str()) {
            *target =
                u32::try_from(*value).map_err(|_| quiet_gate_error(field, "value is too large"))?;
        }
    }
    if let Some(value) = integer_values.get("quiet_gate.cooldown_secs") {
        config.cooldown_millis = (*value)
            .checked_mul(1000)
            .ok_or_else(|| quiet_gate_error("cooldown_secs", "value is too large"))?;
    }
    if let Some(value) = integer_values.get("quiet_gate.daily_quota") {
        config.daily_quota = *value;
    }
    if let Some(value) = string_values.get("quiet_gate.quiet_hours.start") {
        config.quiet_hours.start_minute = parse_minute_of_day(value)?;
    }
    if let Some(value) = string_values.get("quiet_gate.quiet_hours.end") {
        config.quiet_hours.end_minute = parse_minute_of_day(value)?;
    }
    if let Some(value) = string_values.get("quiet_gate.quiet_hours.utc_offset") {
        config.quiet_hours.utc_offset_minutes = parse_utc_offset(value)?;
    }
    config.validate().map_err(notice_config_error)?;
    Ok(config)
}

fn parse_minute_of_day(value: &str) -> Result<u32, ConfigError> {
    let mut parts = value.split(':');
    let hour = parse_two_digit_field(parts.next(), 0, 23)
        .ok_or_else(|| quiet_gate_error("quiet_hours.time", "must be HH:MM"))?;
    let minute = parse_two_digit_field(parts.next(), 0, 59)
        .ok_or_else(|| quiet_gate_error("quiet_hours.time", "must be HH:MM"))?;
    if parts.next().is_some() {
        return Err(quiet_gate_error("quiet_hours.time", "must be HH:MM"));
    }
    Ok(hour * 60 + minute)
}

fn parse_two_digit_field(value: Option<&str>, minimum: u32, maximum: u32) -> Option<u32> {
    let value = value?;
    if value.len() != 2 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let parsed = value.parse::<u32>().ok()?;
    (parsed >= minimum && parsed <= maximum).then_some(parsed)
}

fn parse_utc_offset(value: &str) -> Result<i32, ConfigError> {
    let (sign_digits, multiplier) = if let Some(rest) = value.strip_prefix('+') {
        (rest, 1)
    } else if let Some(rest) = value.strip_prefix('-') {
        (rest, -1)
    } else {
        return Err(quiet_gate_error(
            "quiet_hours.utc_offset",
            "must be +HH:MM or -HH:MM",
        ));
    };
    let mut parts = sign_digits.split(':');
    let hour = parse_two_digit_field(parts.next(), 0, 14)
        .ok_or_else(|| quiet_gate_error("quiet_hours.utc_offset", "must be +HH:MM or -HH:MM"))?;
    let minute = parse_two_digit_field(parts.next(), 0, 59)
        .ok_or_else(|| quiet_gate_error("quiet_hours.utc_offset", "must be +HH:MM or -HH:MM"))?;
    if parts.next().is_some() {
        return Err(quiet_gate_error(
            "quiet_hours.utc_offset",
            "must be +HH:MM or -HH:MM",
        ));
    }
    let minutes = hour * 60 + minute;
    if minutes > 14 * 60 {
        return Err(quiet_gate_error(
            "quiet_hours.utc_offset",
            "must be within 14 hours",
        ));
    }
    Ok(multiplier * minutes as i32)
}

fn notice_config_error(error: crate::contracts::notices::NoticeError) -> ConfigError {
    ConfigError::InvalidQuietGate {
        field: error.field(),
        reason: error.reason(),
    }
}

fn quiet_gate_error(field: &'static str, reason: &'static str) -> ConfigError {
    ConfigError::InvalidQuietGate { field, reason }
}

fn validated_id(value: &str) -> Result<SignalSourceId, ConfigError> {
    SignalSourceId::new(value)
        .map_err(|_| source_error("<invalid>", "id", "must match [a-z0-9_-]{1,64}"))
}

fn validate_unique_sources(sources: &[SignalSourceSettings]) -> Result<(), ConfigError> {
    let mut ids = BTreeSet::new();
    for source in sources {
        if !ids.insert(source.id.as_str()) {
            return Err(source_error(
                source.id.as_str(),
                "id",
                "duplicate source id",
            ));
        }
    }
    Ok(())
}

fn entry_id(entry: &RawEntry) -> &str {
    match entry.get("id") {
        Some(RawValue::String(id)) if SignalSourceId::new(id).is_ok() => id,
        _ => "<unknown>",
    }
}

fn source_error(id: &str, field: &str, reason: &str) -> ConfigError {
    ConfigError::InvalidSignalSource {
        id: id.to_string(),
        field: field.to_string(),
        reason: reason.to_string(),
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
    /// The configured signal source file cannot be loaded. The path is deliberately omitted.
    #[error("invalid signal source configuration file: {reason}")]
    InvalidSignalSourceFile {
        /// Non-sensitive loading failure.
        reason: &'static str,
    },
    /// A signal source table violates the strict RFC 0229 schema. Values are never included.
    #[error("invalid signal source {id}: {field}: {reason}")]
    InvalidSignalSource {
        /// Validated identifier, or a fixed placeholder for a missing/invalid identifier.
        id: String,
        /// Field or table defect.
        field: String,
        /// Non-sensitive validation reason.
        reason: String,
    },
    /// The quiet-gate table violates RFC 0246 and must stop startup before any watcher runs.
    #[error("invalid quiet gate configuration: {field}: {reason}")]
    InvalidQuietGate {
        /// Field or table defect.
        field: &'static str,
        /// Non-sensitive validation reason.
        reason: &'static str,
    },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_source_file_is_loaded_and_validated() {
        let directory = tempfile::TempDir::new().expect("tempdir");
        let path = directory.path().join("signals.toml");
        std::fs::write(
            &path,
            "[[signal_sources]]\nid='docs'\nkind='feed'\nfeed_url='https://example.com/feed.json'",
        )
        .expect("write signal source file");
        let sources = signal_sources_from_file(Some(path.as_os_str())).expect("load sources");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id(), &SignalSourceId::new("docs").expect("id"));
        assert!(
            signal_sources_from_file(None)
                .expect("unset file")
                .is_empty()
        );
    }

    #[test]
    fn signal_source_file_failures_do_not_leak_the_path() {
        let directory = tempfile::TempDir::new().expect("tempdir");
        let secret = directory.path().join("private-signal-sources.toml");
        let missing = signal_sources_from_file(Some(secret.as_os_str()))
            .expect_err("missing file")
            .to_string();
        assert!(!missing.contains("private-signal-sources"), "{missing}");

        std::fs::write(&secret, [0xff, 0xfe]).expect("write non-UTF-8 file");
        let invalid = signal_sources_from_file(Some(secret.as_os_str()))
            .expect_err("non-UTF-8 file")
            .to_string();
        assert!(invalid.contains("UTF-8"), "{invalid}");
        assert!(!invalid.contains("private-signal-sources"), "{invalid}");
    }

    #[test]
    fn toml_basic_strings_support_eight_digit_unicode_escapes() {
        let sources = signal_sources_from_toml(
            "[[signal_sources]]\nid='emoji'\nkind='directory'\nroot=\"/tmp/\\U0001F600\"",
        )
        .expect("TOML Unicode escape");
        assert_eq!(sources[0].root.as_deref(), Some("/tmp/😀"));
        assert!(
            signal_sources_from_toml(
                "[[signal_sources]]\nid='bad'\nkind='directory'\nroot=\"/tmp/\\U0000D800\"",
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod quiet_gate_config_tests {
    use super::*;

    #[test]
    fn parses_defaults_and_signal_source_urgency() {
        let config = quiet_gate_from_toml(
            "[quiet_gate]\nthreshold = 61\n\n[quiet_gate.quiet_hours]\nstart = \"22:00\"\nend = \"07:00\"\nutc_offset = \"-05:00\"",
        )
        .expect("valid quiet gate configuration");
        assert_eq!(config.threshold, 61);
        assert_eq!(config.quiet_hours.start_minute, 22 * 60);
        assert_eq!(config.quiet_hours.end_minute, 7 * 60);
        assert_eq!(config.quiet_hours.utc_offset_minutes, -5 * 60);

        let sources = signal_sources_from_toml(
            "[[signal_sources]]\nid='docs'\nkind='feed'\nfeed_url='https://example.com/feed.json'\nurgency='urgent'",
        )
        .expect("valid sources");
        assert_eq!(sources[0].urgency(), Urgency::Urgent);
    }

    #[test]
    fn rejects_malformed_values_and_startup_boundaries() {
        let cases = [
            "[quiet_gate]\nthreshold = -1",
            "[quiet_gate]\ndaily_quota = 0",
            "[quiet_gate]\ncooldown_secs = 0",
            "[quiet_gate]\nmin_delta = 0",
            "[quiet_gate]\nnormal_delta = 99999999999",
            "[quiet_gate]\nnormal_delta = 0\n[quiet_gate.quiet_hours]\nstart = \"23:00\"\nend = \"08:00\"\nutc_offset = \"+08:00\"",
            "[quiet_gate.quiet_hours]\nutc_offset = \"Asia/Shanghai\"",
            "[quiet_gate.quiet_hours]\nutc_offset = \"+14:01\"",
            "[quiet_gate.quiet_hours]\nutc_offset = \"\"",
            "[quiet_gate.quiet_hours]\nutc_offset = \"＋08:00\"",
            "[quiet_gate]\nthrehold = 60",
            "[quiet_gate.quiet_hours]\nstrt = \"23:00\"",
            "[quiet_gate]\nthreshold = \"60\"",
            "[quiet_gate.quiet_hours]\nstart = 23",
        ];
        for input in cases {
            assert!(quiet_gate_from_toml(input).is_err(), "{input}");
        }
    }

    #[test]
    fn config_startup_calls_the_validator() {
        let config = QuietGateConfig {
            threshold: 0,
            ..QuietGateConfig::default()
        };
        let error = Config::new("data")
            .with_quiet_gate(config)
            .expect_err("invalid config must fail startup");
        assert!(matches!(error, ConfigError::InvalidQuietGate { .. }));
    }

    #[test]
    fn production_file_loads_sources_and_non_default_quiet_gate() {
        let directory = tempfile::TempDir::new().expect("tempdir");
        let path = directory.path().join("signals.toml");
        std::fs::write(
            &path,
            "[[signal_sources]]\nid='docs'\nkind='feed'\nfeed_url='https://example.com/feed.json'\n\n[quiet_gate]\nthreshold=61\nignore_penalty=30\n\n[quiet_gate.quiet_hours]\nstart='22:00'\nend='23:59'\nutc_offset='-05:00'",
        )
        .expect("write runtime config");
        let (sources, quiet_gate) =
            signal_config_from_file(Some(path.as_os_str())).expect("load runtime config");
        assert_eq!(sources.len(), 1);
        assert_eq!(quiet_gate.threshold, 61);
        assert_eq!(quiet_gate.ignore_penalty, 30);
        assert_eq!(quiet_gate.quiet_hours.end_minute, 23 * 60 + 59);
        assert_eq!(quiet_gate.quiet_hours.utc_offset_minutes, -5 * 60);
    }
}
