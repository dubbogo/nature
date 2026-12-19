// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runs the fixed L3 gates with `cargo` inside the Worktree (RFC 0268 section 4).
//!
//! Enforcement point (AGENTS.md invariant 8): the child gets `env_clear()` plus an explicit
//! allow-list, the Worktree as its only working directory and its own process group, so a
//! timeout or a cancellation kills the whole tree instead of the direct child only. Output is
//! drained but never retained: cargo's output names host paths and has no audit value.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::adapters::engines::acp::config::resolve_executable;
use crate::contracts::evolution_l3::{GateError, GateResult, GateRunner, L3Gate};

/// Parent variables forwarded to `cargo` after `env_clear()`.
///
/// Windows needs the profile and temp directories besides `PATH`; `SystemRoot`, `COMSPEC`
/// and `PATHEXT` let `CreateProcess` and the rustup proxies resolve `link.exe` and friends.
#[cfg(windows)]
pub const CARGO_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "SystemRoot",
    "COMSPEC",
    "PATHEXT",
];

/// Parent variables forwarded to `cargo` after `env_clear()`.
///
/// `HOME` stays out: a deployment that relies on the rustup fallbacks sets `CARGO_HOME` and
/// `RUSTUP_HOME` explicitly, which are forwarded.
#[cfg(not(windows))]
pub const CARGO_ENV_ALLOWLIST: &[&str] = &["PATH", "CARGO_HOME", "RUSTUP_HOME"];

/// Reads a child stream into a stack buffer and discards it, so the child never blocks
/// on a full pipe and no output is retained (cargo output names host paths).
async fn drain<S: AsyncRead + Unpin>(stream: S) {
    let mut reader = stream;
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

/// Runs every [`L3Gate`] with `cargo`, resolved on `PATH` unless a program is pinned.
#[derive(Debug, Default, Clone)]
pub struct CargoGateRunner {
    program: Option<PathBuf>,
    /// Test-only replacement for the gate arguments, so a pinned helper ignores cargo's.
    #[cfg(test)]
    arguments: Vec<String>,
}

impl CargoGateRunner {
    /// Pins the executable started for every gate; production resolves `cargo` on `PATH`.
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: Some(program.into()),
            #[cfg(test)]
            arguments: Vec::new(),
        }
    }

    /// Pins the executable and its arguments (tests only).
    #[cfg(test)]
    fn with_arguments(program: impl Into<PathBuf>, arguments: &[&str]) -> Self {
        Self {
            program: Some(program.into()),
            arguments: arguments
                .iter()
                .map(|argument| (*argument).to_string())
                .collect(),
        }
    }

    /// The gate arguments, or the pinned ones in tests.
    #[cfg(not(test))]
    fn arguments(&self, command: &[&'static str]) -> Vec<String> {
        command[1..]
            .iter()
            .map(|argument| (*argument).to_string())
            .collect()
    }

    #[cfg(test)]
    fn arguments(&self, command: &[&'static str]) -> Vec<String> {
        if self.arguments.is_empty() {
            command[1..]
                .iter()
                .map(|argument| (*argument).to_string())
                .collect()
        } else {
            self.arguments.clone()
        }
    }

    /// The exact environment names forwarded to the child on this platform.
    pub fn forwarded_env_names() -> &'static [&'static str] {
        CARGO_ENV_ALLOWLIST
    }
}

#[async_trait]
impl GateRunner for CargoGateRunner {
    async fn run(
        &self,
        gate: L3Gate,
        worktree: &Path,
        timeout_millis: u64,
        cancellation: CancellationToken,
    ) -> Result<GateResult, GateError> {
        let spawn_error = |reason: String| GateError::Spawn { gate, reason };
        let command = gate.command();
        let program = self
            .program
            .clone()
            .or_else(|| resolve_executable(command[0]))
            .ok_or_else(|| spawn_error("cargo is not an executable on PATH".to_string()))?;
        let mut process = Command::new(&program);
        process
            .args(self.arguments(&command))
            .current_dir(worktree)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for name in CARGO_ENV_ALLOWLIST {
            if let Some(value) = std::env::var_os(name) {
                process.env(name, value);
            }
        }
        process.env("SQLX_OFFLINE", "true");
        #[cfg(unix)]
        process.process_group(0);

        let mut child = process
            .spawn()
            .map_err(|error| spawn_error(error.kind().to_string()))?;
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(drain(stdout));
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(drain(stderr));
        }

        let status = tokio::select! {
            status = child.wait() => status.map_err(|error| spawn_error(error.kind().to_string()))?,
            _ = tokio::time::sleep(Duration::from_millis(timeout_millis)) => {
                kill_tree(&mut child).await;
                return Err(GateError::Timeout { gate });
            }
            _ = cancellation.cancelled() => {
                kill_tree(&mut child).await;
                return Err(GateError::Cancelled { gate });
            }
        };
        Ok(if status.success() {
            GateResult::Passed
        } else {
            GateResult::Failed
        })
    }
}

/// Kills the whole process tree the child leads and reaps it.
///
/// `cargo` spawns `rustc`, build scripts and test binaries as grandchildren; killing the
/// direct child alone leaves them running and holding the pipes.
async fn kill_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal};
        if let Some(pid) = child.id()
            && let Some(pid) = Pid::from_raw(pid.cast_signed())
        {
            // ESRCH just means the group is already gone.
            let _ = rustix::process::kill_process_group(pid, Signal::KILL);
        }
    }
    #[cfg(windows)]
    {
        // A Job Object is the documented mechanism, but every API that creates one is
        // `unsafe`; `taskkill /T /F` is the safe equivalent that walks the tree by parent id.
        // It is resolved through `SystemRoot` so the helper itself is not searched on an
        // inherited, uncleared `PATH`.
        if let Some(pid) = child.id() {
            let taskkill = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .map(|root| root.join("System32").join("taskkill.exe"));
            let killed = taskkill
                .and_then(|taskkill| {
                    std::process::Command::new(taskkill)
                        .args(["/PID", &pid.to_string(), "/T", "/F"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|status| status.success())
                        .ok()
                })
                .unwrap_or(false);
            if !killed {
                let _ = child.start_kill();
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = child.start_kill();
    }
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_exactly_the_platform_allow_list() {
        #[cfg(windows)]
        let expected = [
            "PATH",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "SystemRoot",
            "COMSPEC",
            "PATHEXT",
        ];
        #[cfg(not(windows))]
        let expected = ["PATH", "CARGO_HOME", "RUSTUP_HOME"];
        assert_eq!(CargoGateRunner::forwarded_env_names(), &expected[..]);
        assert!(!expected.contains(&"HOME"));
    }

    /// A real child that outlives any budget: `ping` on Windows, `sleep` elsewhere.
    fn long_running_program() -> CargoGateRunner {
        #[cfg(windows)]
        {
            CargoGateRunner::with_arguments(
                std::env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .expect("SystemRoot")
                    .join("System32")
                    .join("ping.exe"),
                &["-n", "1000", "127.0.0.1"],
            )
        }
        #[cfg(not(windows))]
        {
            // coreutils `sleep` ignores no arguments, so its 30 s budget is pinned as well.
            CargoGateRunner::with_arguments(
                resolve_executable("sleep").expect("sleep on PATH"),
                &["30"],
            )
        }
    }

    #[tokio::test]
    async fn a_program_that_cannot_start_is_a_spawn_error() {
        let missing = std::env::temp_dir().join("nature-gate-missing-program");
        let error = CargoGateRunner::with_program(missing)
            .run(
                L3Gate::Fmt,
                &std::env::temp_dir(),
                1_000,
                CancellationToken::new(),
            )
            .await
            .expect_err("missing program");
        assert!(
            matches!(
                error,
                GateError::Spawn {
                    gate: L3Gate::Fmt,
                    ..
                }
            ),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_timed_out_gate_kills_its_child() {
        let started = std::time::Instant::now();
        let error = long_running_program()
            .run(
                L3Gate::Clippy,
                &std::env::temp_dir(),
                500,
                CancellationToken::new(),
            )
            .await
            .expect_err("the child outlives the budget");
        assert_eq!(
            error,
            GateError::Timeout {
                gate: L3Gate::Clippy
            }
        );
        // `kill_tree` reaps the child before returning, so the call ends with the budget.
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_cancelled_gate_is_cancelled_without_waiting() {
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let error = long_running_program()
            .run(L3Gate::Test, &std::env::temp_dir(), 60_000, cancellation)
            .await
            .expect_err("cancelled");
        assert_eq!(error, GateError::Cancelled { gate: L3Gate::Test });
    }
}
