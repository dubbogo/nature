// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runs the fixed L3 gates with `cargo` inside the Worktree (RFC 0268 section 4).
//!
//! Enforcement point (AGENTS.md invariant 8): the child gets `env_clear()` plus an explicit
//! allow-list, the Worktree as its only working directory and its own process group, so a
//! timeout or a cancellation kills the whole tree instead of the direct child only. Output is
//! drained but never retained: cargo's output names host paths and has no audit value.

use std::{path::Path, process::Stdio, time::Duration};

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
/// `HOME` is included because rustup and cargo fall back to `$HOME/.rustup` and
/// `$HOME/.cargo` when `RUSTUP_HOME` / `CARGO_HOME` are unset.
#[cfg(not(windows))]
pub const CARGO_ENV_ALLOWLIST: &[&str] = &["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME"];

/// Upper bound on the output read from each stream; the rest is drained and dropped.
const OUTPUT_CAPTURE_LIMIT: usize = 64 * 1024;

/// Runs every [`L3Gate`] with the `cargo` found on `PATH`.
#[derive(Debug, Default, Clone, Copy)]
pub struct CargoGateRunner;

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
        let program = resolve_executable(command[0])
            .ok_or_else(|| spawn_error("cargo is not an executable on PATH".to_string()))?;
        let mut process = Command::new(&program);
        process
            .args(&command[1..])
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
            tokio::spawn(drain(stdout, OUTPUT_CAPTURE_LIMIT));
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(drain(stderr, OUTPUT_CAPTURE_LIMIT));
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

/// Reads `limit` bytes into a bounded buffer and keeps draining so the child never blocks on
/// a full pipe; nothing is retained beyond the call.
async fn drain<S: AsyncRead + Unpin>(stream: S, limit: usize) {
    let mut reader = stream;
    let mut buffer = [0u8; 8192];
    let mut captured = Vec::with_capacity(limit.min(8192));
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let room = limit.saturating_sub(captured.len());
                captured.extend_from_slice(&buffer[..read.min(room)]);
            }
        }
    }
    drop(captured);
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
        if let Some(pid) = child.id() {
            let killed = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|status| status.success())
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
