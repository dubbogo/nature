// Copyright (c) 2026 OceanBase.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Process boundary for the App Server child.
//!
//! `codex app-server` is not a leaf: it spawns shells and MCP servers of its
//! own. Killing the direct child therefore proves nothing about the processes
//! that can still write to the Workspace. RFC 0010 makes "the previous attempt
//! is provably isolated" a precondition for starting a replacement, so this
//! module owns the whole group and refuses to report success until the group is
//! observed empty.
//!
//! The check is deliberately a *positive* observation of absence rather than a
//! happy path around `kill()`: a group signal can fail for reasons that do not
//! mean the process is gone.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use tokio::process::{Child, Command};

use crate::util::apply_env;

/// A child that leads its own process group.
pub struct Spawned {
    pub child: Child,
    /// Process group id, which equals the child pid because it leads the group.
    pub pgid: u32,
}

/// Whether [`survivors`] reports the group id instead of member pids here.
///
/// Only Linux can enumerate members; elsewhere the verdict is group-level, and
/// an error message that reads like a pid list would send an operator looking
/// for a process that never existed.
#[cfg(all(unix, not(target_os = "linux")))]
const GROUP_LEVEL_LIST: bool = true;
#[cfg(target_os = "linux")]
const GROUP_LEVEL_LIST: bool = false;

/// Where the engine's stderr goes.
///
/// This is a redaction boundary, not a formatting preference. `Discard` is the
/// default: the bytes would otherwise bypass every filter the Harness applies to
/// its own logs, and whatever Codex chooses to print — including a path or a
/// token echoed by a failing request — would land on the host's stderr
/// unfiltered. `Inherit` is the explicit diagnostic opt-in, and a caller that
/// selects it is choosing to widen the redaction boundary for that process; the
/// same reasoning that makes `CODEX_HOME` a precondition applies here, so the
/// unsafe option has to be named at the call site rather than inherited by
/// default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StderrOutput {
    Inherit,
    Discard,
}

/// Spawn `binary` as the leader of a fresh process group.
///
/// Every descendant inherits the group unless it deliberately leaves, so a
/// single `killpg` reaches the whole tree. `kill_on_drop` stays off: dropping the
/// handle must not look like a cleanup that was verified.
pub fn spawn(
    binary: &str,
    args: &[String],
    cwd: &Path,
    env: Option<&BTreeMap<OsString, OsString>>,
    stderr: StderrOutput,
) -> Result<Spawned> {
    #[cfg(not(unix))]
    {
        let _ = (binary, args, cwd, env, stderr);
        bail!(
            "the app-server adapter needs process-group control, which this platform build does not provide"
        );
    }

    #[cfg(unix)]
    {
        let mut command = Command::new(binary);
        command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Never piped: without a drain task the pipe fills and the child
            // blocks. The choice is therefore inherit or discard, and which one
            // is a redaction decision — see `StderrOutput`.
            .stderr(match stderr {
                StderrOutput::Inherit => Stdio::inherit(),
                StderrOutput::Discard => Stdio::null(),
            })
            .kill_on_drop(false)
            .process_group(0);
        apply_env(&mut command, env);
        let child = spawn_retrying_text_busy(&mut command).with_context(|| {
            format!("failed to start `{binary} app-server` in {}", cwd.display())
        })?;
        let pgid = child
            .id()
            .context("child exited before its process group could be read")?;
        Ok(Spawned { child, pgid })
    }
}

/// Terminate the whole group, then prove it is gone.
///
/// Order: SIGTERM the group, wait `grace`, SIGKILL the group, wait `reap`, then
/// poll until the group is empty or `verify` elapses. Returning `Ok` means "no
/// process in this group remains", not "we asked it to stop".
///
/// The escalation is decided by the *group*, not by the leader. A leader that
/// exits on SIGTERM says nothing about its children: a hung tool or an MCP server
/// that ignores SIGTERM survives it, and `wait()` returning successfully must not
/// be mistaken for an empty group.
pub async fn terminate(
    mut child: Child,
    pgid: u32,
    grace: Duration,
    reap: Duration,
    verify: Duration,
) -> Result<()> {
    #[cfg(not(unix))]
    {
        let _ = (child, pgid, grace, reap, verify);
        bail!("process-group termination is unavailable on this platform build")
    }

    #[cfg(unix)]
    {
        signal_group(pgid, libc::SIGTERM);
        let leader_exited = tokio::time::timeout(grace, child.wait()).await.is_ok();
        if leader_exited && survivors(pgid)?.is_empty() {
            return Ok(());
        }
        // Either the leader is still running or a descendant outlived it; both
        // need SIGKILL. Poll first so the common case does not sleep for `reap`.
        signal_group(pgid, libc::SIGKILL);
        if !leader_exited {
            let _ = tokio::time::timeout(reap, child.wait()).await;
        }
        tokio::time::sleep(reap.min(Duration::from_millis(200))).await;

        let deadline = Instant::now() + verify;
        loop {
            let survivors = survivors(pgid)?;
            if survivors.is_empty() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                bail!(
                    "process group {pgid} is still alive after shutdown; still alive: {:?}{}. \
                     A replacement attempt must not start while these can write to the workspace",
                    survivors,
                    if GROUP_LEVEL_LIST {
                        " (on this platform the list is the group id itself, not member pids)"
                    } else {
                        ""
                    }
                );
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

/// Spawn, retrying briefly on `ETXTBSY`.
///
/// `ETXTBSY` here is almost always transient and self-inflicted: a concurrent
/// fork inherited the write handle of an executable this process just wrote, and
/// `execve` refuses to run a file that is open for writing. Retrying a handful of
/// times converges once that child exits; failing instead would make "the engine
/// could not start" depend on unrelated timing.
#[cfg(unix)]
fn spawn_retrying_text_busy(command: &mut Command) -> std::io::Result<Child> {
    let mut attempts = 0u32;
    loop {
        match command.spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            outcome => return outcome,
        }
    }
}

#[cfg(unix)]
fn signal_group(pgid: u32, signal: libc::c_int) {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return;
    }
    // SAFETY: `killpg` takes a group id and a signal; no memory is involved.
    // ESRCH (already gone) is the expected outcome on the second call and is not
    // an error, so the return value is intentionally ignored here — the
    // authoritative answer comes from `survivors`.
    unsafe {
        libc::killpg(pgid as libc::pid_t, signal);
    }
}

/// Processes still alive in the group.
///
/// A zombie is reported as gone on Linux: it has released every resource that
/// could write, and only its parent's `wait` is outstanding, so counting it
/// would block every restart until someone happens to reap.
///
/// On other unix platforms the answer is a *group-level* one: `killpg(pgid, 0)`
/// proves whether the group still has a member, and the returned vector then
/// holds the pgid itself rather than member pids — this platform exposes no
/// member list, and therefore no process state either, without walking the
/// process table. A zombie that has not been reaped yet keeps that check
/// positive, so the verify loop can report the group as alive for a moment
/// after everything in it has already died; it converges once the zombie is
/// reaped, and it never reports empty while a live member remains. Callers must
/// not read the vector as a pid list.
pub fn survivors(pgid: u32) -> Result<Vec<u32>> {
    #[cfg(target_os = "linux")]
    {
        linux_survivors(pgid)
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        if pgid == 0 || pgid > i32::MAX as u32 {
            bail!("process group id {pgid} is out of range and cannot be inspected");
        }
        // `killpg(pgid, 0)` performs the permission and existence check without
        // sending a signal: 0 means at least one member is alive.
        // SAFETY: signal 0 only performs the existence check.
        let outcome = unsafe { libc::killpg(pgid as libc::pid_t, 0) };
        if outcome == 0 {
            return Ok(vec![pgid]);
        }
        // Read errno before anything else can overwrite it.
        absent_group(pgid, std::io::Error::last_os_error().raw_os_error())
    }

    #[cfg(not(unix))]
    {
        let _ = pgid;
        bail!("process-group inspection is unavailable on this platform build")
    }
}

/// What a failed `killpg(pgid, 0)` means.
///
/// Only `ESRCH` is a positive observation that the group is gone. `EPERM` says
/// the group exists and this process may not signal it, which is the one case
/// where the fence cannot be proven — reporting "empty" there would tell the
/// caller a replacement attempt may start while the old one can still write to
/// the Workspace. Anything else is an inspection failure, not an absence.
#[cfg(all(unix, not(target_os = "linux")))]
fn absent_group(pgid: u32, errno: Option<i32>) -> Result<Vec<u32>> {
    match errno {
        Some(libc::ESRCH) => Ok(Vec::new()),
        Some(libc::EPERM) => bail!(
            "process group {pgid} still exists but this process may not signal it; \
             the group cannot be proven empty, so no replacement attempt may start"
        ),
        Some(other) => bail!("cannot inspect process group {pgid}: errno {other}"),
        None => bail!("cannot inspect process group {pgid}: no errno reported"),
    }
}

#[cfg(target_os = "linux")]
fn linux_survivors(pgid: u32) -> Result<Vec<u32>> {
    let mut alive = Vec::new();
    for entry in std::fs::read_dir("/proc")
        .context("cannot enumerate /proc to verify process-group quiescence")?
    {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            // The process exited between readdir and open; absence is the answer.
            continue;
        };
        let Some((state, pgrp)) = parse_stat(&stat) else {
            continue;
        };
        if pgrp == pgid && state != 'Z' {
            alive.push(pid);
        }
    }
    alive.sort_unstable();
    Ok(alive)
}

/// Read `state` and `pgrp` out of `/proc/<pid>/stat`.
///
/// The command name is parenthesised and may itself contain spaces or `)`, so
/// the fields are counted from the *last* `)` rather than split naively: field 2
/// is the name, field 3 the state, field 5 the process group.
#[cfg(target_os = "linux")]
fn parse_stat(stat: &str) -> Option<(char, u32)> {
    let close = stat.rfind(')')?;
    let rest = stat.get(close + 1..)?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let _ppid = fields.next()?;
    let pgrp: u32 = fields.next()?.parse().ok()?;
    Some((state, pgrp))
}

#[cfg(all(test, unix, not(target_os = "linux")))]
mod group_probe_tests {
    use super::*;

    #[test]
    fn only_esrch_is_an_observed_empty_group() {
        assert_eq!(
            absent_group(42, Some(libc::ESRCH)).expect("ESRCH is a positive observation"),
            Vec::<u32>::new()
        );
    }

    #[test]
    fn eperm_is_a_failure_because_absence_was_not_observed() {
        let error = absent_group(42, Some(libc::EPERM))
            .expect_err("a group we may not signal must not read as empty")
            .to_string();
        assert!(
            error.contains("42") && error.contains("may not signal"),
            "the failure must name the group and the reason: {error}"
        );
    }

    #[test]
    fn an_unexpected_errno_is_a_failure_rather_than_an_empty_group() {
        assert!(absent_group(42, Some(libc::EINVAL)).is_err());
        assert!(absent_group(42, None).is_err());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_grandchild_in_the_group_does_not_survive_shutdown() {
        let spawned = spawn(
            "sh",
            &["-c".into(), "sleep 30 & sleep 30".into()],
            Path::new("."),
            None,
            StderrOutput::Discard,
        )
        .expect("spawn a process group");
        let pgid = spawned.pgid;
        // Let the shell start its children before the group is signalled.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !survivors(pgid).expect("inspect group").is_empty(),
            "the fixture must actually have live members"
        );

        terminate(
            spawned.child,
            pgid,
            Duration::from_millis(300),
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .await
        .expect("the group must be empty after shutdown");

        assert!(survivors(pgid).expect("inspect group").is_empty());
    }

    /// A descendant that survives SIGTERM must still be killed after the leader
    /// exits. The leader exiting proves nothing about the group, and treating
    /// `wait()` success as "done" leaves the survivor holding the workspace.
    #[tokio::test]
    async fn a_descendant_ignoring_sigterm_dies_after_the_leader_exits() {
        let spawned = spawn(
            "sh",
            &[
                "-c".into(),
                // Leader: replaced by `sleep`, which dies on SIGTERM instantly.
                // Grandchild: SIG_IGN for TERM, inherited by its own child.
                "( trap '' TERM; sleep 300 ) & exec sleep 300".into(),
            ],
            Path::new("."),
            None,
            StderrOutput::Discard,
        )
        .expect("spawn a process group");
        let pgid = spawned.pgid;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !survivors(pgid).expect("inspect group").is_empty(),
            "the fixture must have a TERM-ignoring member"
        );

        terminate(
            spawned.child,
            pgid,
            // Short grace: the leader exits well inside it, so the escalation has
            // to be driven by the group rather than by `wait()` timing out.
            Duration::from_millis(400),
            Duration::from_millis(400),
            Duration::from_secs(2),
        )
        .await
        .expect("the TERM-ignoring descendant must be killed and observed gone");

        assert!(survivors(pgid).expect("inspect group").is_empty());
    }

    #[test]
    fn stat_parsing_survives_parentheses_and_spaces_in_the_command_name() {
        // Field order: pid (comm) state ppid pgrp ...
        let stat = "1234 (sh -c (weird) name) S 1 4242 4242 0 -1";
        assert_eq!(parse_stat(stat), Some(('S', 4242)));
    }

    #[test]
    fn a_zombie_is_not_counted_as_a_survivor() {
        // Zombies cannot write; treating them as alive would block every restart
        // until the parent happens to reap.
        assert_eq!(parse_stat("7 (x) Z 1 99 99 0"), Some(('Z', 99)));
    }
}
