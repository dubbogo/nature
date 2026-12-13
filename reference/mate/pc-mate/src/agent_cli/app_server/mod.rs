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

//! Experimental Codex App Server (stdio) client. RFC 19.
//!
//! Responsibilities, and the reason each one lives here rather than in a caller:
//!
//! - **Correlation**: responses can arrive out of order, so every request owns a
//!   one-shot slot keyed by id. A response with an unknown id is dropped, not
//!   mistaken for the next request's result.
//! - **Refusal over invention**: a server-initiated request is answered with a
//!   refusal. Unattended runs have no human to ask, and auto-approving would make
//!   the Harness opinionated about policy it does not own.
//! - **Bounded delivery**: the event queue has a fixed capacity. Losses are
//!   counted in `dropped_events()`, and a non-zero count makes the current turn
//!   unreliable: silently dropping events would make "completed" and "partly
//!   completed" indistinguishable. A notification this adapter models but cannot
//!   read counts as a loss for the same reason.
//! - **Bounded waits**: a write and a reply each have a deadline, so a child that
//!   stops reading or stops answering fails the caller instead of hanging it.
//! - **Provable shutdown**: closing the handle tears down the whole process group
//!   and verifies it is empty (see [`process`]).
//!
//! Deliberately absent: Thread steering, resume, plugin/MCP management, and any
//! notion of approval policy. Those belong to callers or to a later RFC.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::ChildStdout;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

mod preflight;
mod process;
pub mod protocol;

pub use preflight::{parse_version, probe, Probe};
pub use process::StderrOutput;
pub use protocol::{Compatibility, Snapshot};

/// Default number of undelivered events the worker will buffer.
pub const DEFAULT_EVENT_CAPACITY: usize = 1024;

/// Default number of queued commands (requests, shutdown).
const COMMAND_CAPACITY: usize = 128;

/// The environment variable the child reads its configuration root from.
const CODEX_HOME: &str = "CODEX_HOME";

/// A protocol-level failure returned by the server for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "app-server error {}: {}",
            self.code, self.message
        )
    }
}

impl std::error::Error for RpcError {}

/// Something the server told us, translated into Mate's vocabulary.
///
/// Anything not in [`protocol::REQUIRED`] surfaces as `Unknown` rather than
/// failing the stream: an upstream addition must not break a running turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    ThreadStarted {
        thread_id: String,
    },
    TurnStarted {
        thread_id: String,
        turn_id: String,
    },
    TurnCompleted {
        thread_id: String,
        turn_id: String,
        status: String,
    },
    ItemCompleted {
        thread_id: String,
        turn_id: String,
        item_type: String,
    },
    AgentMessageDelta {
        thread_id: String,
        turn_id: String,
        item_id: String,
        delta: String,
    },
    TurnError {
        thread_id: String,
        turn_id: String,
        message: String,
        will_retry: bool,
    },
    Unknown {
        method: String,
    },
    Disconnected {
        reason: String,
    },
}

/// How to start one app-server process.
#[derive(Debug, Clone)]
pub struct StartOptions {
    pub binary: String,
    pub cwd: PathBuf,
    /// Explicit allowlist result. [`AppServer::start`] refuses a missing or empty
    /// map: inheriting the parent environment lets the engine read whatever
    /// configuration root the operator happens to have. `None` is only accepted
    /// by [`AppServer::start_unchecked`], which exists for fixtures.
    pub env: Option<BTreeMap<OsString, OsString>>,
    /// `-c key=value` overrides. Note what this does *not* do: `-c` overrides one
    /// key, it does not stop Codex from reading `config.toml`, and `app-server`
    /// has no `--ignore-user-config` (only `exec` does). A controlled
    /// `CODEX_HOME` is the only enforcement point for which config file exists at
    /// all.
    pub config_overrides: Vec<String>,
    /// Where the engine's stderr goes. Defaults to [`StderrOutput::Discard`];
    /// inheriting it is a deliberate diagnostic choice. See [`StderrOutput`].
    pub stderr: StderrOutput,
    /// Budget for the protocol probe (`--version` plus one schema generation).
    pub preflight_timeout: Duration,
    /// Budget for one request's reply (`initialize`, `thread/start`, …).
    ///
    /// A build that accepts a request and then stays alive without answering
    /// would otherwise hold the caller forever: the worker keeps reading
    /// stdout, so nothing else breaks the wait. Bounding it mirrors the bounded
    /// write in [`write_frame`], and on the handshake path the failure still
    /// runs the process-group fence before it is returned.
    pub request_timeout: Duration,
    pub event_capacity: usize,
    pub grace: Duration,
    pub reap: Duration,
    pub verify: Duration,
    /// Extra arguments placed after `app-server --stdio`. Kept for diagnostics
    /// and tests; production callers leave it empty.
    pub extra_args: Vec<String>,
}

impl StartOptions {
    pub fn new(binary: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            cwd: cwd.into(),
            env: None,
            config_overrides: Vec::new(),
            stderr: StderrOutput::Discard,
            preflight_timeout: Duration::from_secs(60),
            request_timeout: Duration::from_secs(30),
            event_capacity: DEFAULT_EVENT_CAPACITY,
            grace: Duration::from_secs(5),
            reap: Duration::from_secs(5),
            verify: Duration::from_secs(5),
            extra_args: Vec::new(),
        }
    }
}

enum Command {
    Request {
        method: String,
        params: Value,
        reply: oneshot::Sender<Result<Value, RpcError>>,
    },
    Shutdown {
        /// Signalled once the group has been terminated and observed. The
        /// outcome itself is left in `AppServer::exit`, so it cannot be lost when
        /// nobody is waiting on this signal.
        done: oneshot::Sender<()>,
    },
}

/// The worker's verdict on the group fence, written exactly once before it stops.
type ExitSlot = Arc<std::sync::Mutex<Option<Result<()>>>>;

/// A live connection to one `codex app-server --stdio` process.
pub struct AppServer {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    worker: JoinHandle<()>,
    process_group: u32,
    dropped: Arc<AtomicUsize>,
    exit: ExitSlot,
    compatibility: Option<Compatibility>,
    request_timeout: Duration,
}

impl AppServer {
    /// Start the child only after the build has proved it speaks this protocol.
    ///
    /// Two gates run before anything is spawned or spawned against:
    ///
    /// 1. `CODEX_HOME` must be in the caller's environment allowlist. Without it
    ///    the child would fall back to the operator's own configuration root,
    ///    where MCP servers and hooks of unknown provenance can be registered.
    /// 2. The build must declare every method in [`protocol::REQUIRED`]. A build
    ///    missing `turn/interrupt` is refused here, by name, instead of failing
    ///    mid-turn with a method-not-found after the caller has spent tokens.
    ///
    /// Both are deliberately absent from [`Self::start_unchecked`], which exists
    /// for fixtures that cannot satisfy them.
    pub async fn start(options: StartOptions) -> Result<Self> {
        let home = explicit_home(options.env.as_ref())?;

        let probed = preflight::probe(
            &options.binary,
            options.env.as_ref(),
            options.preflight_timeout,
        )
        .await?;
        let outcome = probed.compatibility(&protocol::snapshots());
        if let Compatibility::Incompatible { missing, .. } = &outcome {
            bail!(
                "Codex {} does not speak the methods this adapter depends on; missing: {}",
                probed.version,
                missing.join(", ")
            );
        }

        Self::launch(options, Some(home), Some(outcome)).await
    }

    /// Start without the protocol probe and without requiring `CODEX_HOME`.
    ///
    /// This exists for behaviour tests that drive a shell script standing in for
    /// the engine. Both skipped checks are enforcement points in production, so a
    /// caller outside `cfg(test)` has to justify using this: prefer [`Self::start`].
    pub async fn start_unchecked(options: StartOptions) -> Result<Self> {
        let home = options
            .env
            .as_ref()
            .and_then(|env| home_in(env).map(Path::to_path_buf));
        Self::launch(options, home, None).await
    }

    /// Spawn, handshake, verify the home. Shared by both entry points.
    async fn launch(
        options: StartOptions,
        expected_home: Option<PathBuf>,
        compatibility: Option<Compatibility>,
    ) -> Result<Self> {
        if options.event_capacity == 0 {
            bail!("event capacity must be at least 1; a zero-capacity queue cannot report backlog");
        }

        let mut args = vec!["app-server".to_string(), "--stdio".to_string()];
        for override_value in &options.config_overrides {
            args.push("-c".to_string());
            args.push(override_value.clone());
        }
        args.extend(options.extra_args.iter().cloned());

        let spawned = process::spawn(
            &options.binary,
            &args,
            &options.cwd,
            options.env.as_ref(),
            options.stderr,
        )?;
        let pgid = spawned.pgid;
        let mut child = spawned.child;

        let stdin = child
            .stdin
            .take()
            .context("app-server stdin is unavailable")?;
        let stdout = child
            .stdout
            .take()
            .context("app-server stdout is unavailable")?;

        let (command_tx, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel(options.event_capacity);
        let dropped = Arc::new(AtomicUsize::new(0));
        let worker_dropped = Arc::clone(&dropped);
        let exit: ExitSlot = Arc::new(std::sync::Mutex::new(None));
        let worker_exit = Arc::clone(&exit);

        let worker = tokio::spawn(
            Worker {
                child,
                stdin,
                lines: BufReader::new(stdout).lines(),
                commands: command_rx,
                emitter: Emitter {
                    tx: event_tx,
                    dropped: worker_dropped,
                },
                timeouts: WorkerTimeouts {
                    grace: options.grace,
                    reap: options.reap,
                    verify: options.verify,
                },
                pgid,
                exit: worker_exit,
            }
            .run(),
        );

        let mut server = Self {
            commands: command_tx,
            events: event_rx,
            worker,
            process_group: pgid,
            dropped,
            exit,
            compatibility,
            request_timeout: options.request_timeout,
        };

        let client_info = json!({
            "clientInfo": {
                "name": "mate-harness",
                "version": env!("CARGO_PKG_VERSION"),
            }
        });
        match server.call(protocol::INITIALIZE, client_info).await {
            Ok(result) => {
                if let Some(expected) = expected_home {
                    if let Err(error) = verify_codex_home(&result, &expected) {
                        // The handshake succeeded against the wrong home: closing
                        // here is cheaper than discovering it after a turn has
                        // written state into it.
                        let fence = server.close_now().await;
                        return Err(with_fence(error, fence));
                    }
                }
                Ok(server)
            }
            Err(error) => {
                // The child may be alive even though the handshake failed.
                let fence = server.close_now().await;
                Err(with_fence(
                    anyhow::anyhow!("app-server handshake failed: {error}"),
                    fence,
                ))
            }
        }
    }

    /// The process group id, useful for diagnostics and for tests that assert
    /// nothing survived shutdown.
    pub fn process_group(&self) -> u32 {
        self.process_group
    }

    /// What the preflight decided about this build, or `None` when the caller
    /// used [`Self::start_unchecked`].
    pub fn compatibility(&self) -> Option<&Compatibility> {
        self.compatibility.as_ref()
    }

    /// Events lost since this process started, across every turn.
    ///
    /// Two things increment it: an event the bounded queue had no room for, and
    /// a notification this adapter models whose payload could not be read (see
    /// [`translate`]). Both leave the caller without evidence it would have
    /// acted on.
    ///
    /// The counter is monotonic: it is not reset per turn, because a loss during
    /// one turn must not silently disappear when the next one begins. Take a
    /// baseline before a turn and compare with [`Self::dropped_since`] instead of
    /// testing this value for zero.
    pub fn dropped_events(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Events lost since `baseline` was read from [`Self::dropped_events`].
    ///
    /// Any non-zero result means the event stream for that turn is incomplete:
    /// "completed" can no longer be distinguished from "partly completed", so the
    /// turn has to be treated as failed rather than accepted on partial evidence.
    /// A notification outside [`protocol::REQUIRED`] is *not* counted: upstream
    /// additions are expected traffic, not a loss.
    pub fn dropped_since(&self, baseline: usize) -> usize {
        self.dropped
            .load(Ordering::Relaxed)
            .saturating_sub(baseline)
    }

    /// Open a thread and return its Engine-side id.
    pub async fn start_thread(&self, cwd: &std::path::Path) -> Result<String> {
        let params = json!({ "cwd": cwd.to_string_lossy() });
        let result = self.call(protocol::THREAD_START, params).await?;
        result
            .get("thread")
            .and_then(|thread| thread.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .context("thread/start response did not carry a thread id")
    }

    /// Start one turn and return its id. Events arrive through [`Self::next_event`].
    pub async fn start_turn(&self, thread_id: &str, text: &str) -> Result<String> {
        let params = json!({
            "threadId": thread_id,
            "input": [{ "type": "text", "text": text }],
        });
        let result = self.call(protocol::TURN_START, params).await?;
        result
            .get("turn")
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .context("turn/start response did not carry a turn id")
    }

    /// Ask the engine to stop a turn. Interruption is best effort by contract:
    /// the turn still ends with a `turn/completed` notification.
    pub async fn interrupt(&self, thread_id: &str, turn_id: &str) -> Result<()> {
        let params = json!({ "threadId": thread_id, "turnId": turn_id });
        self.call(protocol::TURN_INTERRUPT, params).await?;
        Ok(())
    }

    /// The next event, or `None` once the worker has stopped.
    pub async fn next_event(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// Close stdin, terminate the group, and report whether it is gone.
    ///
    /// The fence result is read from the worker's exit slot rather than from the
    /// command reply. The worker can stop on its own — the engine closes stdout,
    /// a frame fails to write, the handle is dropped — and in those cases nobody
    /// is waiting on a reply. Reporting `Ok` there would tell the caller the
    /// group is empty when it may not be, which is the one thing this layer must
    /// never guess.
    pub async fn shutdown(self) -> Result<()> {
        let Self {
            commands,
            worker,
            events,
            exit,
            ..
        } = self;
        drop(events);
        let (done_tx, done_rx) = oneshot::channel();
        if commands
            .send(Command::Shutdown { done: done_tx })
            .await
            .is_ok()
        {
            let _ = done_rx.await;
        }
        let _ = worker.await;
        take_exit(&exit)
    }

    async fn close_now(&mut self) -> Result<()> {
        let (done_tx, done_rx) = oneshot::channel();
        if self
            .commands
            .send(Command::Shutdown { done: done_tx })
            .await
            .is_ok()
        {
            let _ = done_rx.await;
        }
        let _ = (&mut self.worker).await;
        take_exit(&self.exit)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.commands
            .send(Command::Request {
                method: method.to_string(),
                params,
                reply: reply_tx,
            })
            .await
            .map_err(|_| anyhow::anyhow!("app-server worker is no longer running"))?;
        // Bounded for the same reason the write is: a child that reads the
        // request and never answers produces no EOF and no error, so an
        // unbounded wait would hold `start()` — and any caller — forever. The
        // worker keeps the slot until a late reply arrives or it stops, and a
        // late reply is dropped there because the receiver is gone, so a
        // timed-out call can never be mistaken for a successful one.
        let reply = tokio::time::timeout(self.request_timeout, reply_rx)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "app-server did not reply to `{method}` within {:?}",
                    self.request_timeout
                )
            })?;
        match reply {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(anyhow::Error::new(error)),
            Err(_) => bail!("app-server worker dropped the reply for `{method}`"),
        }
    }
}

struct WorkerTimeouts {
    grace: Duration,
    reap: Duration,
    verify: Duration,
}

/// Find a `CODEX_HOME` entry in an allowlist.
///
/// An entry whose value is empty does not count as "the caller chose one". A
/// blank value is what a config file with an empty field produces, and what an
/// allowlist assembled from an unset optional variable produces; the engine
/// reads it as no home at all and falls back to the operator's own `~/.codex` —
/// the same fallback this gate exists to stop. Presence of the key is therefore
/// not enough: the value has to name a configuration root.
fn home_in(env: &BTreeMap<OsString, OsString>) -> Option<&Path> {
    env.iter()
        .find(|(key, value)| {
            key.to_str() == Some(CODEX_HOME) && !value.to_string_lossy().trim().is_empty()
        })
        .map(|(_, value)| Path::new(value))
}

/// The home the caller must have chosen, or a refusal explaining why there is no
/// safe default.
///
/// Defaulting to "whatever the parent process has" is the failure this guards:
/// `~/.codex/config.toml` can register MCP servers and hooks, so an inherited
/// home turns an unattended run into a call into tools of unknown provenance.
/// `-c` is not an alternative — it overrides a key inside that file, it does not
/// stop the file from being read. An empty value is refused for the same reason
/// as a missing key: both leave the child without a configuration root the
/// caller picked.
fn explicit_home(env: Option<&BTreeMap<OsString, OsString>>) -> Result<PathBuf> {
    let Some(env) = env else {
        bail!(
            "no environment was provided; the app-server needs an explicit allowlist containing \
             {CODEX_HOME}, not an inherited one (`start_unchecked` skips this check, for fixtures only)"
        );
    };
    home_in(env).map(Path::to_path_buf).with_context(|| {
        format!(
            "the environment passed to the app-server has no usable {CODEX_HOME} (missing or \
                 empty); refusing to let the child fall back to a configuration root the caller \
                 did not choose"
        )
    })
}

/// Read the worker's fence verdict. A worker that stopped without writing one —
/// because it panicked — is reported as a failure, never as an empty group.
fn take_exit(slot: &ExitSlot) -> Result<()> {
    let taken = slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    match taken {
        Some(outcome) => outcome,
        None => bail!("the app-server worker stopped without reporting the process-group fence"),
    }
}

/// Keep the primary failure, but do not hide a fence failure behind it.
fn with_fence(primary: anyhow::Error, fence: Result<()>) -> anyhow::Error {
    match fence {
        Ok(()) => primary,
        Err(fence) => anyhow::anyhow!(
            "{primary:#}; additionally the process group did not verify as empty: {fence:#}"
        ),
    }
}

/// Drops events greedily and counts the loss.
///
/// A counter rather than a marker event: an in-stream marker would need a free
/// slot, and taking that slot drops the very event it was meant to announce.
struct Emitter {
    tx: mpsc::Sender<Event>,
    dropped: Arc<AtomicUsize>,
}

impl Emitter {
    fn send(&mut self, event: Event) {
        if let Err(error) = self.tx.try_send(event) {
            if matches!(error, mpsc::error::TrySendError::Full(_)) {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Count an event the caller needed and will not get in a usable form.
    ///
    /// Same counter as a queue overflow on purpose: from the caller's side both
    /// mean "the stream for this turn is incomplete", and the decision it drives
    /// — treat the turn as failed — is the same.
    fn count_loss(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

/// Assert that the child really runs against the `CODEX_HOME` the caller chose.
///
/// `initialize` echoes the server's own `$CODEX_HOME` (Codex 0.175.0), which
/// turns "we passed an allowlisted environment" from an assumption into an
/// observation: an inherited variable, a `-c` override, or a wrapper script that
/// ignores the environment all show up here, before a turn spends tokens and
/// writes history into a home the caller did not pick.
fn verify_codex_home(result: &Value, expected: &Path) -> Result<()> {
    let Some(reported) = result.get("codexHome").and_then(Value::as_str) else {
        // Older builds do not report it. Failing on a missing diagnostic field
        // would reject a build that is otherwise perfectly usable.
        return Ok(());
    };
    if same_path(Path::new(reported), expected) {
        return Ok(());
    }
    bail!(
        "app-server reported codexHome {reported}, but the caller set {}; \
         refusing to run against a home the caller did not choose",
        expected.display()
    )
}

/// Path equality that survives a trailing slash or a symlinked temp directory.
fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// Everything the worker task owns, so the task entry point stays a struct
/// rather than an eight-argument function.
struct Worker {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    commands: mpsc::Receiver<Command>,
    emitter: Emitter,
    timeouts: WorkerTimeouts,
    pgid: u32,
    exit: ExitSlot,
}

impl Worker {
    async fn run(self) {
        let Worker {
            child,
            mut stdin,
            mut lines,
            mut commands,
            mut emitter,
            timeouts,
            pgid,
            exit,
        } = self;
        let mut pending: HashMap<u64, oneshot::Sender<Result<Value, RpcError>>> = HashMap::new();
        let mut next_id: u64 = 0;
        let mut disconnect: Option<String> = None;
        let mut shutdown_done: Option<oneshot::Sender<()>> = None;

        loop {
            tokio::select! {
                command = commands.recv() => {
                    match command {
                        Some(Command::Request { method, params, reply }) => {
                            next_id += 1;
                            let id = next_id;
                            // No `"jsonrpc"` member. Upstream's `JSONRPCRequest`
                            // declares only id / method / params / trace, and its
                            // module doc says it "neither sends nor expects" the
                            // version field. Sending it works today only because
                            // nothing sets `deny_unknown_fields`; a frame that
                            // carries a field the peer never declared is a frame
                            // that breaks the moment the peer gets stricter.
                            let frame = json!({
                                "id": id,
                                "method": method,
                                "params": params,
                            });
                            match write_frame(&mut stdin, &frame).await {
                                Ok(()) => {
                                    pending.insert(id, reply);
                                }
                                Err(error) => {
                                    let _ = reply.send(Err(RpcError { code: -32000, message: error.to_string() }));
                                    disconnect = Some(format!("failed to write `{method}`: {error}"));
                                    break;
                                }
                            }
                        }
                        Some(Command::Shutdown { done }) => {
                            shutdown_done = Some(done);
                            break;
                        }
                        None => {
                            // No handles left; behave like an explicit shutdown so the
                            // group is still torn down.
                            break;
                        }
                    }
                }
                line = lines.next_line() => {
                    match line {
                        Ok(Some(line)) => {
                            if let Err(error) = handle_line(&line, &mut pending, &mut emitter, &mut stdin).await {
                                disconnect = Some(error.to_string());
                                break;
                            }
                        }
                        Ok(None) => {
                            disconnect = Some("app-server closed its stdout".to_string());
                            break;
                        }
                        Err(error) => {
                            disconnect = Some(format!("reading app-server stdout failed: {error}"));
                            break;
                        }
                    }
                }
            }
        }

        // Closing stdin is the first half of a graceful stop; the engine exits on EOF.
        drop(stdin);

        // Fail every outstanding request: a caller awaiting a reply must not hang on
        // a process that is already gone.
        if let Some(reason) = disconnect.as_deref() {
            for (_, reply) in pending.drain() {
                let _ = reply.send(Err(RpcError {
                    code: -32000,
                    message: format!("app-server disconnected: {reason}"),
                }));
            }
            emitter.send(Event::Disconnected {
                reason: reason.to_string(),
            });
        } else {
            for (_, reply) in pending.drain() {
                let _ = reply.send(Err(RpcError {
                    code: -32000,
                    message: "app-server shut down before replying".to_string(),
                }));
            }
        }

        let terminated =
            process::terminate(child, pgid, timeouts.grace, timeouts.reap, timeouts.verify).await;

        // Publish the verdict before signalling: `shutdown()` may not be the one
        // waiting (the worker can stop on its own), and a verdict only delivered
        // through a reply channel would be lost in exactly those cases.
        *exit.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(terminated);
        if let Some(done) = shutdown_done {
            let _ = done.send(());
        }
    }
}

async fn write_frame(stdin: &mut tokio::process::ChildStdin, frame: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(frame)?;
    line.push(b'\n');
    // A write can block when the child stops reading. Bounding it keeps the
    // worker able to notice that the child died instead of wedging.
    tokio::time::timeout(Duration::from_secs(10), async {
        stdin.write_all(&line).await?;
        stdin.flush().await
    })
    .await
    .map_err(|_| anyhow::anyhow!("writing to app-server timed out"))?
    .context("writing to app-server failed")
}

async fn handle_line(
    line: &str,
    pending: &mut HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>,
    emitter: &mut Emitter,
    stdin: &mut tokio::process::ChildStdin,
) -> Result<()> {
    let message: Value = serde_json::from_str(line)
        .with_context(|| format!("app-server sent a line that is not JSON: {line}"))?;

    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id").cloned();

    match (method, id) {
        // A response to one of our requests.
        (None, Some(id)) => {
            let Some(key) = as_id(&id) else {
                return Ok(());
            };
            let Some(reply) = pending.remove(&key) else {
                // Not ours: ignore instead of mis-attributing it to a live caller.
                return Ok(());
            };
            if let Some(error) = message.get("error") {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
                let text = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unspecified app-server error")
                    .to_string();
                let _ = reply.send(Err(RpcError {
                    code,
                    message: text,
                }));
            } else {
                let result = message.get("result").cloned().unwrap_or(Value::Null);
                let _ = reply.send(Ok(result));
            }
        }
        // A notification.
        (Some(method), None) => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            let event = translate(method, &params);
            // An unmodelled method is ordinary traffic. A modelled one we could
            // not read is a loss: the caller would otherwise accept a turn whose
            // payload shape we guessed wrong as a turn that completed.
            if models(method) && matches!(event, Event::Unknown { .. }) {
                emitter.count_loss();
            }
            emitter.send(event);
        }
        // A server-initiated request: refuse, never approve.
        (Some(method), Some(id)) => {
            let response = refusal(method);
            // `JSONRPCResponse` is `{id, result}` and `JSONRPCError` is
            // `{id, error}`; neither declares a version member.
            let frame = match response {
                Ok(result) => json!({ "id": id, "result": result }),
                Err(error) => json!({ "id": id, "error": error }),
            };
            write_frame(stdin, &frame).await?;
        }
        (None, None) => {
            // Neither a request nor a notification: not a JSON-RPC message.
        }
    }
    Ok(())
}

fn as_id(value: &Value) -> Option<u64> {
    value.as_u64()
}

/// Response for a server request we will not satisfy.
///
/// The shapes come from the protocol snapshot: approvals answer `decline`,
/// elicitation answers `decline`, and a question that needs a human gets no
/// answers. Guessing `denied` (the intuitive word) would be rejected upstream.
fn refusal(method: &str) -> Result<Value, Value> {
    match method {
        protocol::APPROVAL_COMMAND | protocol::APPROVAL_FILE_CHANGE => {
            Ok(json!({ "decision": "decline" }))
        }
        protocol::REQUEST_USER_INPUT => Ok(json!({ "answers": {} })),
        protocol::MCP_ELICITATION => Ok(json!({ "action": "decline" })),
        // Unknown or out of scope.
        _ => Err(json!({
            "code": -32601,
            "message": format!("method not supported by this adapter: {method}"),
        })),
    }
}

/// Notifications this adapter claims to understand.
///
/// The distinction matters for loss accounting: an unmodelled method is
/// expected traffic and says nothing about the turn, while a modelled method
/// whose payload could not be read means the caller is missing an event it
/// would have acted on.
fn models(method: &str) -> bool {
    matches!(
        method,
        protocol::NOTIFY_THREAD_STARTED
            | protocol::NOTIFY_TURN_STARTED
            | protocol::NOTIFY_TURN_COMPLETED
            | protocol::NOTIFY_ITEM_COMPLETED
            | protocol::NOTIFY_AGENT_DELTA
            | protocol::NOTIFY_ERROR
    )
}

/// Read one string at `path` out of a notification payload.
fn field<'a>(params: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cursor = params;
    for key in path {
        cursor = cursor.get(key)?;
    }
    cursor.as_str()
}

/// Translate one notification into Mate's vocabulary.
///
/// A modelled notification whose payload does not carry the fields this adapter
/// reads becomes [`Event::Unknown`] rather than an event with empty strings in
/// it. An empty `turn_id` would make "the turn completed" and "this payload has
/// a shape nobody verified" indistinguishable to the caller, and unlike a
/// dropped event that confusion leaves no trace in the loss counter. The caller
/// distinguishes the two `Unknown` cases with [`models`], and counts the
/// unreadable one as a loss.
fn translate(method: &str, params: &Value) -> Event {
    let text = |path: &[&str]| field(params, path).map(str::to_string);
    let modelled = || -> Option<Event> {
        Some(match method {
            protocol::NOTIFY_THREAD_STARTED => Event::ThreadStarted {
                thread_id: text(&["thread", "id"])?,
            },
            protocol::NOTIFY_TURN_STARTED => Event::TurnStarted {
                thread_id: text(&["threadId"])?,
                turn_id: text(&["turn", "id"])?,
            },
            protocol::NOTIFY_TURN_COMPLETED => Event::TurnCompleted {
                thread_id: text(&["threadId"])?,
                turn_id: text(&["turn", "id"])?,
                // `status` is what makes "completed" and "failed" different, so
                // a completion without it is not a completion we can report.
                status: text(&["turn", "status"])?,
            },
            protocol::NOTIFY_ITEM_COMPLETED => Event::ItemCompleted {
                thread_id: text(&["threadId"])?,
                turn_id: text(&["turnId"])?,
                item_type: text(&["item", "type"])?,
            },
            protocol::NOTIFY_AGENT_DELTA => Event::AgentMessageDelta {
                thread_id: text(&["threadId"])?,
                turn_id: text(&["turnId"])?,
                item_id: text(&["itemId"])?,
                // An empty delta is a legitimate chunk boundary, not a shape
                // mismatch: the identifiers above are what identify the event.
                delta: params
                    .get("delta")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
            protocol::NOTIFY_ERROR => Event::TurnError {
                thread_id: text(&["threadId"])?,
                turn_id: text(&["turnId"])?,
                message: text(&["error", "message"])
                    .unwrap_or_else(|| "unspecified engine error".to_string()),
                will_retry: params
                    .get("willRetry")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            _ => return None,
        })
    };
    match modelled() {
        Some(event) => event,
        None => Event::Unknown {
            method: method.to_string(),
        },
    }
}

#[cfg(test)]
mod tests;
