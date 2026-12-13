// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! ACP engine: drives an external Agent CLI over the Agent Client Protocol (spec §2.2, §5).
//!
//! # Shape
//!
//! One Session owns one agent process and one protocol connection. That is the simplest mapping
//! that satisfies "closing a Session reclaims the whole process tree" (spec §5 item 9): there is no
//! shared process whose lifetime would have to be reference-counted, and no second Session that
//! could observe another Session's notifications.
//!
//! # Why the process is spawned here and not through the SDK
//!
//! The SDK's `AcpAgent` appends environment variables (`std_cmd.envs(...)`) but never clears them
//! and offers no `current_dir`, so using it would inherit the host environment and profile — a
//! direct violation of spec §5 items 2-4. This module spawns the child with `env_clear()`, an
//! explicit allowlist, an isolated HOME and its own process group, then hands the pipes to the SDK
//! through `ByteStreams`, which the SDK documents as the supported way to plug in a transport.

pub mod config;
mod events;
pub mod preset;
mod process;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    CancelNotification, ContentBlock, InitializeRequest, NewSessionRequest, PermissionOptionKind,
    PromptRequest, RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SelectedPermissionOutcome, SessionNotification, SessionUpdate, StopReason, TextContent,
};
use agent_client_protocol::{Agent, ByteStreams, Client};
use async_trait::async_trait;
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot};
use tokio::time::timeout;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use tracing::{debug, info, warn};

use crate::contracts::errors::{AgentError, EngineError};
use crate::contracts::events::AgentEvent;
use crate::contracts::models::{EffortTier, Lane, SessionId, TaskId};
use crate::contracts::permissions::{PermissionDecision, PermissionRequest};
use crate::contracts::ports::{AgentEnginePort, AgentSession, PermissionHandler, SessionOptions};
use crate::kernel::tool_name::{NormalizedTool, normalize_tool_call};

use self::config::AcpEngineConfig;
use self::events::{Mapped, map_update};
use self::process::SpawnedAgent;

/// Number of commands a Session can queue before `prompt`/`close` have to wait.
const COMMAND_QUEUE: usize = 8;

/// How many tool-call names are remembered for permission requests that omit the name.
const NAME_CACHE_LIMIT: usize = 256;

/// Hand-off point for the Session identifier once the handshake completes.
///
/// Shared rather than moved into the connection closure on purpose: when an agent dies during the
/// handshake the SDK can fail **before** running that closure, and the caller would then get a
/// generic "connection ended" instead of the agent's own stderr and exit status. Both parties take
/// the sender, and the first one to take it is the one that reports the outcome.
type HandshakeSlot = Arc<Mutex<Option<oneshot::Sender<Result<String, AgentError>>>>>;

/// Takes the handshake sender; `None` means the outcome was already reported.
fn take_handshake(slot: &HandshakeSlot) -> Option<oneshot::Sender<Result<String, AgentError>>> {
    slot.lock().ok().and_then(|mut slot| slot.take())
}

/// Reports the handshake outcome, if nobody has reported it yet.
fn report_handshake(slot: &HandshakeSlot, outcome: Result<String, AgentError>) {
    if let Some(sender) = take_handshake(slot) {
        let _ = sender.send(outcome);
    }
}

fn startup_failed(engine_id: &str, reason: String) -> AgentError {
    AgentError::Engine(EngineError::StartupFailed {
        engine: engine_id.to_string(),
        reason,
    })
}

/// The explanation carried by an error, without re-wrapping "engine error: ... failed to start".
fn failure_reason(error: &AgentError) -> String {
    match error {
        AgentError::Engine(EngineError::StartupFailed { reason, .. }) => reason.clone(),
        other => other.to_string(),
    }
}

/// Engine adapter for external ACP agents.
pub struct AcpEngine {
    id: &'static str,
    config: AcpEngineConfig,
    permission: Arc<dyn PermissionHandler>,
}

impl AcpEngine {
    /// Builds an engine, validating its configuration eagerly.
    ///
    /// Eager validation keeps configuration errors out of the prompt path: a bad timeout or a
    /// missing environment variable name is reported when the runtime is assembled, not when the
    /// first user message arrives.
    pub fn new(
        id: &'static str,
        config: AcpEngineConfig,
        permission: Arc<dyn PermissionHandler>,
    ) -> Result<Self, AgentError> {
        config.validate(id)?;
        Ok(Self {
            id,
            config,
            permission,
        })
    }

    /// Launch configuration.
    pub fn config(&self) -> &AcpEngineConfig {
        &self.config
    }
}

/// Prints the id and command only: the permission handler is a trait object and printing it would
/// say nothing useful.
impl std::fmt::Debug for AcpEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpEngine")
            .field("id", &self.id)
            .field("command", &self.config.command())
            .finish()
    }
}

#[async_trait]
impl AgentEnginePort for AcpEngine {
    fn id(&self) -> &'static str {
        self.id
    }

    async fn create_session(
        &self,
        options: SessionOptions,
    ) -> Result<Box<dyn AgentSession>, AgentError> {
        let session = AcpSession::connect(
            self.id,
            self.config.clone(),
            self.permission.clone(),
            options,
        )
        .await?;
        Ok(Box::new(session))
    }

    async fn health_check(&self) -> Result<(), AgentError> {
        // Phase 1 checks reachability only: resolving the executable is cheap enough to run before
        // every Session while a full handshake probe would double startup cost.
        if resolve_executable(&self.config).is_none() {
            return Err(AgentError::Engine(EngineError::Unhealthy {
                engine: self.id.to_string(),
                reason: format!(
                    "`{}` is not an executable file on PATH",
                    self.config.command()
                ),
            }));
        }
        Ok(())
    }
}

/// Resolves the configured command the way a shell would, without spawning anything.
fn resolve_executable(config: &AcpEngineConfig) -> Option<PathBuf> {
    let command = config.command();
    let candidate = Path::new(command);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(command))
        .find(|candidate| candidate.is_file())
}

/// Commands the driver task accepts while the connection is live.
enum Command {
    Prompt {
        text: String,
        reply: oneshot::Sender<Result<String, AgentError>>,
    },
    Cancel,
    Close {
        reply: oneshot::Sender<()>,
    },
}

/// An established ACP Session.
#[derive(Debug)]
pub struct AcpSession {
    session_id: String,
    closed: AtomicBool,
    commands: mpsc::Sender<Command>,
    events: Arc<Mutex<Option<mpsc::Sender<AgentEvent>>>>,
    finished: Arc<Notify>,
    shutdown_grace: Duration,
}

impl AcpSession {
    /// Starts the agent, performs the handshake and returns a ready Session.
    async fn connect(
        engine_id: &'static str,
        config: AcpEngineConfig,
        permission: Arc<dyn PermissionHandler>,
        options: SessionOptions,
    ) -> Result<Self, AgentError> {
        let workdir = PathBuf::from(&options.workdir);
        if !workdir.is_absolute() {
            return Err(AgentError::Engine(EngineError::StartupFailed {
                engine: engine_id.to_string(),
                reason: format!("workdir must be absolute, got {}", workdir.display()),
            }));
        }

        let (commands_tx, commands_rx) = mpsc::channel(COMMAND_QUEUE);
        let (ready_tx, ready_rx) = oneshot::channel();
        let ready: HandshakeSlot = Arc::new(Mutex::new(Some(ready_tx)));
        let state = DriverState {
            engine_id,
            config: config.clone(),
            workdir,
            lane: options.lane,
            session_id: Arc::new(Mutex::new(None)),
            events: Arc::new(Mutex::new(None)),
            text: Arc::new(Mutex::new(String::new())),
            names: Arc::new(Mutex::new(HashMap::new())),
            permission,
            finished: Arc::new(Notify::new()),
        };
        let finished = state.finished.clone();

        tokio::spawn(run_driver(state, commands_rx, ready));

        let session_id = match ready_rx.await {
            Ok(Ok(session_id)) => session_id,
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                // Only reachable if the driver task was aborted before it could report.
                return Err(startup_failed(
                    engine_id,
                    "the agent connection ended before the handshake completed".to_string(),
                ));
            }
        };

        Ok(Self {
            session_id,
            closed: AtomicBool::new(false),
            commands: commands_tx,
            events: Arc::new(Mutex::new(None)),
            finished,
            shutdown_grace: config.shutdown_grace_value(),
        })
    }
}

#[async_trait]
impl AgentSession for AcpSession {
    fn session_id(&self) -> &str {
        &self.session_id
    }

    async fn prompt(
        &self,
        input: String,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<String, AgentError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(AgentError::SessionClosed {
                session_id: self.session_id.clone(),
            });
        }
        *self.events.lock().expect("event sink lock is not poisoned") = Some(event_tx);

        let (reply_tx, reply_rx) = oneshot::channel();
        let sent = self
            .commands
            .send(Command::Prompt {
                text: input,
                reply: reply_tx,
            })
            .await;
        if sent.is_err() {
            return Err(AgentError::SessionClosed {
                session_id: self.session_id.clone(),
            });
        }

        let result = reply_rx.await.unwrap_or_else(|_| {
            Err(AgentError::SessionClosed {
                session_id: self.session_id.clone(),
            })
        });
        *self.events.lock().expect("event sink lock is not poisoned") = None;
        result
    }

    async fn set_effort(&self, tier: EffortTier) -> Result<(), AgentError> {
        // Spec §2.3: ACP agents expose no unified effort control, so the request is accepted and
        // ignored instead of being smuggled into the prompt text.
        debug!(
            session = %self.session_id,
            tier = tier.as_str(),
            "acp engine ignores set_effort; the agent has no dynamic effort control"
        );
        Ok(())
    }

    async fn cancel(&self) -> Result<(), AgentError> {
        // Idempotent by design: cancelling a finished turn is not an error.
        let _ = self.commands.send(Command::Cancel).await;
        Ok(())
    }

    async fn close(&self) -> Result<(), AgentError> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(Command::Close { reply: reply_tx })
            .await
            .is_err()
        {
            return Ok(());
        }
        let _ = reply_rx.await;

        // Wait for the driver to finish tearing the process down, bounded so close() cannot hang.
        let budget = self.shutdown_grace * 3;
        if timeout(budget, self.finished.notified()).await.is_err() {
            warn!(
                session = %self.session_id,
                "session close timed out waiting for the agent process to be reclaimed"
            );
        }
        Ok(())
    }
}

/// State shared between the driver task, the protocol handlers and the Session handle.
struct DriverState {
    engine_id: &'static str,
    config: AcpEngineConfig,
    workdir: PathBuf,
    lane: Lane,
    session_id: Arc<Mutex<Option<String>>>,
    events: Arc<Mutex<Option<mpsc::Sender<AgentEvent>>>>,
    text: Arc<Mutex<String>>,
    /// Names seen on `ToolCall` updates, so a permission request that omits the name can still be
    /// authorized by the name the agent already declared for that call.
    names: Arc<Mutex<HashMap<String, NormalizedTool>>>,
    permission: Arc<dyn PermissionHandler>,
    finished: Arc<Notify>,
}

impl DriverState {
    /// Pushes one event to the current turn's sink, if any.
    fn emit(&self, event: AgentEvent) {
        let Ok(sink) = self.events.lock() else {
            return;
        };
        if let Some(sink) = sink.as_ref()
            && sink.try_send(event).is_err()
        {
            debug!("agent event sink is closed or full; the event was dropped");
        }
    }
}

/// Runs one agent process and one protocol connection for a single Session.
async fn run_driver(
    state: DriverState,
    mut commands: mpsc::Receiver<Command>,
    ready: HandshakeSlot,
) {
    let engine_id = state.engine_id;
    let (agent, stdin, stdout) =
        match SpawnedAgent::spawn(&state.config, engine_id, &state.workdir).await {
            Ok(parts) => parts,
            Err(error) => {
                report_handshake(&ready, Err(error));
                state.finished.notify_waiters();
                return;
            }
        };

    let transport = ByteStreams::new(stdin.compat_write(), stdout.compat());
    let agent = Arc::new(AsyncMutex::new(agent));
    let state = Arc::new(state);
    let notification_state = state.clone();
    let permission_state = state.clone();
    let session_state = state.clone();
    let session_agent = agent.clone();
    let session_ready = ready.clone();

    let result = Client
        .v1()
        .name("nature")
        .on_receive_notification(
            async move |notification: SessionNotification, _cx| {
                handle_notification(&notification_state, &notification.update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _cx| {
                let response = handle_permission_request(&permission_state, request).await;
                responder.respond(response)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let outcome = run_session(
                &cx,
                &session_state,
                &session_agent,
                &mut commands,
                &session_ready,
            )
            .await;
            if let Err(error) = outcome {
                warn!(engine = engine_id, error = %error, "acp session ended with an error");
            }
            Ok(())
        })
        .await;

    let mut agent = agent.lock().await;
    if let Err(error) = &result {
        debug!(engine = engine_id, error = %error, "acp connection ended");
        // The Session never became usable and nobody has told the caller why. The agent's own
        // stderr and exit status are the only useful part of this failure, so attach them.
        let pending = ready.lock().map(|slot| slot.is_some()).unwrap_or_default();
        if pending {
            let early = agent.early_exit_error(engine_id).await;
            report_handshake(
                &ready,
                Err(startup_failed(
                    engine_id,
                    format!(
                        "{}; the connection closed before the handshake completed: {error}",
                        failure_reason(&early)
                    ),
                )),
            );
        }
    }

    agent
        .terminate(engine_id, state.config.shutdown_grace_value())
        .await;
    drop(agent);
    state.finished.notify_waiters();
}

/// Performs the handshake and then serves commands until the Session is closed.
async fn run_session(
    cx: &ConnectionTo<Agent>,
    state: &DriverState,
    agent: &AsyncMutex<SpawnedAgent>,
    commands: &mut mpsc::Receiver<Command>,
    ready: &HandshakeSlot,
) -> Result<(), AgentError> {
    let engine_id = state.engine_id;
    let handshake = state.config.handshake_timeout_value();

    let initialized = timeout(
        handshake,
        cx.send_request(InitializeRequest::new(
            agent_client_protocol::schema::ProtocolVersion::V1,
        ))
        .block_task(),
    )
    .await;
    match initialized {
        Err(_) => {
            // A timeout says nothing about *why* the agent stayed silent; its stderr often does.
            let stderr = agent.lock().await.stderr_text();
            if !stderr.is_empty() {
                warn!(engine = engine_id, stderr = %stderr, "agent stderr before the handshake timed out");
            }
            report_handshake(
                ready,
                Err(AgentError::Timeout {
                    millis: millis(handshake),
                }),
            );
            return Ok(());
        }
        Ok(Err(error)) => {
            // A child that died during the handshake closes stdout; the SDK reports that as a
            // transport error, and the captured stderr plus exit status explain why (spec §5
            // items 6 and 7).
            let early = agent.lock().await.early_exit_error(engine_id).await;
            report_handshake(
                ready,
                Err(startup_failed(
                    engine_id,
                    format!(
                        "{}; initialize also failed: {error}",
                        failure_reason(&early)
                    ),
                )),
            );
            return Ok(());
        }
        Ok(Ok(response)) => {
            debug!(engine = engine_id, agent = ?response.agent_info, "acp handshake completed");
        }
    }

    let new_session = timeout(
        handshake,
        cx.send_request(NewSessionRequest::new(state.workdir.clone()))
            .block_task(),
    )
    .await;
    let session_id = match new_session {
        Err(_) => {
            report_handshake(
                ready,
                Err(AgentError::Timeout {
                    millis: millis(handshake),
                }),
            );
            return Ok(());
        }
        Ok(Err(error)) => {
            let early = agent.lock().await.early_exit_error(engine_id).await;
            report_handshake(
                ready,
                Err(startup_failed(
                    engine_id,
                    format!(
                        "{}; session/new also failed: {error}",
                        failure_reason(&early)
                    ),
                )),
            );
            return Ok(());
        }
        Ok(Ok(response)) => response.session_id.0.to_string(),
    };

    *state
        .session_id
        .lock()
        .expect("session id lock is not poisoned") = Some(session_id.clone());
    info!(engine = engine_id, session = %session_id, "acp session created");
    report_handshake(ready, Ok(session_id.clone()));

    while let Some(command) = commands.recv().await {
        match command {
            Command::Prompt { text, reply } => {
                let result = run_prompt(cx, state, &session_id, text).await;
                let _ = reply.send(result);
            }
            Command::Cancel => {
                debug!(session = %session_id, "forwarding cancellation to the agent");
                let _ = cx.send_notification(CancelNotification::new(session_id.clone()));
            }
            Command::Close { reply } => {
                let _ = reply.send(());
                break;
            }
        }
    }
    Ok(())
}

/// Sends one prompt turn and maps its outcome.
async fn run_prompt(
    cx: &ConnectionTo<Agent>,
    state: &DriverState,
    session_id: &str,
    text: String,
) -> Result<String, AgentError> {
    if let Ok(mut buffer) = state.text.lock() {
        buffer.clear();
    }

    let budget = state.config.prompt_timeout_value();
    let request = PromptRequest::new(
        session_id.to_string(),
        vec![ContentBlock::Text(TextContent::new(text))],
    );
    let outcome = timeout(budget, cx.send_request(request).block_task()).await;

    let result = match outcome {
        Err(_) => {
            // The turn is still running on the agent side; cancel it so the process is not left
            // executing something the Runtime has stopped waiting for.
            let _ = cx.send_notification(CancelNotification::new(session_id.to_string()));
            Err(AgentError::Timeout {
                millis: millis(budget),
            })
        }
        Ok(Err(error)) => Err(AgentError::Protocol {
            reason: format!("prompt failed: {error}"),
        }),
        Ok(Ok(response)) => match response.stop_reason {
            StopReason::EndTurn => Ok(state
                .text
                .lock()
                .map(|buffer| buffer.clone())
                .unwrap_or_default()),
            StopReason::Cancelled => Err(AgentError::Cancelled),
            other => Err(AgentError::Protocol {
                reason: format!("turn ended with {other:?}"),
            }),
        },
    };

    match &result {
        Ok(_) => state.emit(AgentEvent::Completed),
        Err(error) => state.emit(AgentEvent::Failed {
            message: error.to_string(),
        }),
    }
    result
}

/// Applies one protocol update: publishes its event and remembers tool-call names.
fn handle_notification(state: &DriverState, update: &SessionUpdate) {
    if let SessionUpdate::ToolCall(call) = update {
        let raw_input = call
            .raw_input
            .as_ref()
            .map(std::string::ToString::to_string);
        if let Ok(tool) = normalize_tool_call(call.name.as_deref(), raw_input.as_deref()) {
            remember_name(&state.names, call.tool_call_id.0.to_string(), tool);
        }
    }

    match map_update(update) {
        Mapped::Event(event) => {
            if let AgentEvent::TextDelta { text } = &event
                && let Ok(mut buffer) = state.text.lock()
            {
                buffer.push_str(text);
            }
            state.emit(event);
        }
        Mapped::InvalidToolName { call_id, reason } => {
            // Audit log only: the raw input may carry secrets, the normalized name is unusable by
            // definition, and this call must never reach the permission layer.
            warn!(
                engine = state.engine_id,
                call_id = %call_id,
                reason = %reason,
                "tool call name could not be normalized; treating it as a hard denial"
            );
        }
        Mapped::Ignored(why) => debug!(reason = why, "session update has no AgentEvent mapping"),
    }
}

/// Records a name for later permission requests, keeping the map bounded.
fn remember_name(
    names: &Mutex<HashMap<String, NormalizedTool>>,
    call_id: String,
    tool: NormalizedTool,
) {
    let Ok(mut names) = names.lock() else {
        return;
    };
    if names.len() >= NAME_CACHE_LIMIT {
        names.clear();
    }
    names.insert(call_id, tool);
}

/// Answers one permission request from the agent.
async fn handle_permission_request(
    state: &DriverState,
    request: RequestPermissionRequest,
) -> RequestPermissionResponse {
    let call_id = request.tool_call.tool_call_id.0.to_string();
    let remembered = state
        .names
        .lock()
        .ok()
        .and_then(|names| names.get(&call_id).cloned());

    let tool = match remembered {
        Some(tool) => Ok(tool),
        None => {
            let raw_input = request
                .tool_call
                .fields
                .raw_input
                .as_ref()
                .map(std::string::ToString::to_string);
            normalize_tool_call(
                request.tool_call.fields.name.as_deref(),
                raw_input.as_deref(),
            )
        }
    };

    let tool = match tool {
        Ok(tool) => tool,
        Err(error) => {
            // Hard denial by construction: the handler is not consulted, so no answer from a human
            // can turn an unverifiable name into an authorized call (spec §5.1).
            warn!(
                engine = state.engine_id,
                call_id = %call_id,
                error = %error,
                "permission request rejected: tool name failed normalization"
            );
            return reject_response(&request);
        }
    };

    let session_id = state
        .session_id
        .lock()
        .ok()
        .and_then(|id| id.clone())
        .unwrap_or_default();
    let decision_request = PermissionRequest {
        session_id: SessionId::new(session_id),
        // Phase 1 has no Task identity at the Session level yet; the Task Lane arrives in Phase 3
        // with the scheduler that owns it.
        task_id: Option::<TaskId>::None,
        lane: state.lane,
        normalized_tool_name: tool.name,
        raw_input: request
            .tool_call
            .fields
            .raw_input
            .as_ref()
            .map(std::string::ToString::to_string)
            .unwrap_or_default(),
        workdir: state.workdir.display().to_string(),
        mcp_server: tool.mcp_server,
    };

    match state.permission.decide(&decision_request).await {
        Ok(PermissionDecision::AllowOnce) => match select_option(&request, true) {
            Some(option_id) => allow_response(option_id),
            None => reject_response(&request),
        },
        Ok(PermissionDecision::Deny { reason }) => {
            debug!(tool = %decision_request.normalized_tool_name, reason = %reason, "permission denied");
            reject_response(&request)
        }
        Err(error) => {
            warn!(error = %error, "permission handler failed; rejecting the call");
            reject_response(&request)
        }
    }
}

/// Picks an option by kind, never by position or title: titles come from the agent.
fn select_option(request: &RequestPermissionRequest, allow: bool) -> Option<String> {
    let kinds = if allow {
        [
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::AllowAlways,
        ]
    } else {
        [
            PermissionOptionKind::RejectOnce,
            PermissionOptionKind::RejectAlways,
        ]
    };
    for kind in kinds {
        if let Some(option) = request.options.iter().find(|option| option.kind == kind) {
            return Some(option.option_id.0.to_string());
        }
    }
    None
}

fn allow_response(option_id: String) -> RequestPermissionResponse {
    RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
        SelectedPermissionOutcome::new(option_id),
    ))
}

fn reject_response(request: &RequestPermissionRequest) -> RequestPermissionResponse {
    match select_option(request, false) {
        Some(option_id) => allow_response(option_id),
        None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
    }
}

/// Milliseconds of `duration`, saturating at `u64::MAX`.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
