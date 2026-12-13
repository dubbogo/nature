// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Launch configuration for one ACP agent (spec §5, RFC 0012 §4.3).
//!
//! The configuration is deliberately explicit: it lists the environment variables the agent may
//! see, where its profile lives and how long each phase may take. Nothing is inherited from the
//! host except the values of variables named here, so "what can this agent read" is answerable
//! from the configuration alone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;

use crate::contracts::errors::{AgentError, EngineError};

/// Environment variables copied from the host when present (spec §5 item 3).
///
/// `PATH` is required for `npx`-style launchers, the locale variables keep UTF-8 output stable,
/// and `TERM` is passed so agents that probe it do not emit control sequences for a terminal that
/// does not exist. Nothing else is inherited: in particular no API key, proxy or SSH agent socket.
const HOST_ENV_ALLOWLIST: &[&str] = &["PATH", "LANG", "LC_ALL", "TERM"];

/// Default handshake budget (spec §5 item 5).
const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Default budget for the child to exit on its own after stdin EOF (spec §5 item 9).
const DEFAULT_SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Default budget for one prompt turn.
const DEFAULT_PROMPT_TIMEOUT: Duration = Duration::from_secs(600);

/// One ACP agent's launch and timing configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpEngineConfig {
    command: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    data_dir: PathBuf,
    profile_dir: Option<PathBuf>,
    handshake_timeout: Duration,
    shutdown_grace: Duration,
    prompt_timeout: Duration,
}

impl AcpEngineConfig {
    /// Builds a configuration for `command`, with profiles under `data_dir`.
    pub fn new(command: impl Into<String>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            command: command.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            data_dir: data_dir.into(),
            profile_dir: None,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            shutdown_grace: DEFAULT_SHUTDOWN_GRACE,
            prompt_timeout: DEFAULT_PROMPT_TIMEOUT,
        }
    }

    /// Appends one command-line argument.
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Appends command-line arguments.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Releases one host environment variable to the child under the same name.
    pub fn env(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.env.insert(name.clone(), name);
        self
    }

    /// Releases host variable `host` to the child as `child_name`.
    pub fn env_as(mut self, child_name: impl Into<String>, host_name: impl Into<String>) -> Self {
        self.env.insert(child_name.into(), host_name.into());
        self
    }

    /// Uses `dir` as the agent's HOME instead of a per-agent directory under `data_dir`.
    ///
    /// Needed to reuse a profile that was authenticated in advance. The resolved path is logged at
    /// spawn time so "which profile did this agent see" is never a guess.
    pub fn profile_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.profile_dir = Some(dir.into());
        self
    }

    /// Overrides the handshake budget.
    pub fn handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    /// Overrides the shutdown grace.
    pub fn shutdown_grace(mut self, grace: Duration) -> Self {
        self.shutdown_grace = grace;
        self
    }

    /// Overrides the per-turn prompt budget.
    pub fn prompt_timeout(mut self, timeout: Duration) -> Self {
        self.prompt_timeout = timeout;
        self
    }

    /// Command to launch.
    pub fn command(&self) -> &str {
        &self.command
    }

    /// Arguments passed to the command.
    pub fn arguments(&self) -> &[String] {
        &self.args
    }

    /// Environment variables released to the child, as `child name -> host name`.
    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// Handshake budget.
    pub fn handshake_timeout_value(&self) -> Duration {
        self.handshake_timeout
    }

    /// Grace period before escalating signals.
    pub fn shutdown_grace_value(&self) -> Duration {
        self.shutdown_grace
    }

    /// Per-turn prompt budget.
    pub fn prompt_timeout_value(&self) -> Duration {
        self.prompt_timeout
    }

    /// Directory used as the agent's HOME and as the base for `XDG_*`.
    pub fn profile_home(&self, engine_name: &str) -> PathBuf {
        match &self.profile_dir {
            Some(dir) => dir.clone(),
            None => self.data_dir.join("agents").join(engine_name).join("home"),
        }
    }

    /// Checks the configuration before any process is spawned.
    ///
    /// Failures are reported as [`EngineError::StartupFailed`] so the caller sees a configuration
    /// problem, not a mysterious agent crash later.
    pub fn validate(&self, engine_id: &str) -> Result<(), AgentError> {
        let fail = |reason: String| {
            Err(AgentError::Engine(EngineError::StartupFailed {
                engine: engine_id.to_string(),
                reason,
            }))
        };

        if self.command.trim().is_empty() {
            return fail("command is empty".to_string());
        }
        if self.handshake_timeout.is_zero() {
            return fail("handshake timeout must be greater than zero".to_string());
        }
        if self.shutdown_grace.is_zero() {
            return fail("shutdown grace must be greater than zero".to_string());
        }
        if self.prompt_timeout.is_zero() {
            return fail("prompt timeout must be greater than zero".to_string());
        }
        for (child_name, host_name) in &self.env {
            if !valid_env_name(child_name) {
                return fail(format!("`{child_name}` is not a valid environment name"));
            }
            if !valid_env_name(host_name) {
                return fail(format!("`{host_name}` is not a valid environment name"));
            }
        }
        Ok(())
    }

    /// Builds the child command with a cleared environment and the explicit allowlist.
    ///
    /// `workdir` becomes the child's current directory and is also what the agent reports as the
    /// session's working directory.
    pub(crate) fn build_command(
        &self,
        engine_id: &str,
        workdir: &Path,
    ) -> Result<(Command, PathBuf), AgentError> {
        self.validate(engine_id)?;
        let profile = self.profile_home(engine_id_suffix(engine_id));
        prepare_profile(&profile).map_err(|reason| {
            AgentError::Engine(EngineError::StartupFailed {
                engine: engine_id.to_string(),
                reason,
            })
        })?;

        let mut command = Command::new(&self.command);
        command.args(&self.args);
        command.env_clear();
        command.current_dir(workdir);
        command.kill_on_drop(true);

        for name in HOST_ENV_ALLOWLIST {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.env("HOME", &profile);
        for (child, sub) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_DATA_HOME", "data"),
        ] {
            command.env(child, profile.join(sub));
        }
        command.env("TMPDIR", profile.join("tmp"));

        for (child_name, host_name) in &self.env {
            let value = std::env::var_os(host_name).ok_or_else(|| {
                AgentError::Engine(EngineError::StartupFailed {
                    engine: engine_id.to_string(),
                    reason: format!("environment variable `{host_name}` is not set"),
                })
            })?;
            command.env(child_name, value);
        }

        #[cfg(unix)]
        {
            // Own process group: the only way to signal the whole tree when the agent is launched
            // through a wrapper (`npx -> node`), which otherwise leaves an orphan behind.
            command.process_group(0);
        }

        Ok((command, profile))
    }
}

/// The `<name>` part of `<kind>:<name>`, used as the per-agent directory name.
fn engine_id_suffix(engine_id: &str) -> &str {
    engine_id
        .split_once(':')
        .map_or(engine_id, |(_, name)| name)
}

/// Creates the isolated profile directories and restricts them to the owner.
fn prepare_profile(profile: &Path) -> Result<(), String> {
    for dir in [
        profile.to_path_buf(),
        profile.join("config"),
        profile.join("cache"),
        profile.join("data"),
        profile.join("tmp"),
    ] {
        std::fs::create_dir_all(&dir).map_err(|error| {
            format!("cannot create profile directory {}: {error}", dir.display())
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(profile, mode).map_err(|error| {
            format!(
                "cannot restrict profile directory {}: {error}",
                profile.display()
            )
        })?;
    }
    Ok(())
}

/// Whether `name` is a portable environment variable name.
fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
