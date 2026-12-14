// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Ports: the core's only interface surface towards infrastructure.
//!
//! Constraints (spec §4.6):
//!
//! - parameters and return values may only use primitive types, domain enums/newtypes,
//!   domain errors and `Result`;
//! - no `sqlx`, `rusqlite`, `reqwest`, `rmcp` or `agent_client_protocol` types;
//! - no transaction handle may be passed in or returned; when "same transaction" semantics
//!   are required, the adapter guarantees them inside its own implementation.
//!
//! `nature-archcheck` enforces the first two mechanically rather than relying on reviewer
//! discipline.

use async_trait::async_trait;
use tokio::sync::mpsc;

use super::errors::{AgentError, PermissionError, ToolError};
use super::events::AgentEvent;
use super::models::{EffortTier, Lane};
use super::permissions::{PermissionDecision, PermissionRequest};

/// Parameters for creating a Session.
///
/// Phase 0 keeps this to the minimum set. Phase 1 adds fields according to what the official
/// SDK actually offers, but **new fields must be domain or primitive types**; SDK config
/// structs are never forwarded through the contract layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOptions {
    /// Lane the Session belongs to.
    pub lane: Lane,
    /// Working directory (root path visible to the task).
    pub workdir: String,
    /// Initial effort tier.
    pub effort: EffortTier,
    /// Model to use; `None` lets the Engine decide.
    pub model: Option<String>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            lane: Lane::Chat,
            workdir: ".".to_string(),
            effort: EffortTier::Low,
            model: None,
        }
    }
}

/// An established Agent Session.
///
/// Lifecycle and concurrency: one Session allows only one active prompt at a time (spec §7.2).
/// The caller (ChatSessionPool / TaskLane) enforces that constraint; the Port does not
/// duplicate it.
#[async_trait]
pub trait AgentSession: Send + Sync {
    /// Session identifier.
    fn session_id(&self) -> &str;

    /// Sends one prompt and streams execution events through `event_tx`.
    ///
    /// The return value is the final text result of that turn. Once `event_tx` is closed the
    /// implementation should stop pushing events.
    ///
    /// **One Session carries one turn at a time** (spec §7.2). A second call while a turn is
    /// running must return `AgentError::SessionBusy` immediately: it must not queue, and it must
    /// not be silently serialized, because a caller that was handed an answer for the wrong prompt
    /// has no way to notice. Sessions are independent of each other and may run concurrently.
    async fn prompt(
        &self,
        input: String,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<String, AgentError>;

    /// Adjusts the effort tier.
    ///
    /// `Ok(())` means the **Runtime accepted the request**, not that the underlying model
    /// actually reasons at that tier. Engines without dynamic tiers also return `Ok(())` and
    /// ignore the request (spec §2.3).
    async fn set_effort(&self, tier: EffortTier) -> Result<(), AgentError>;

    /// Cancels the current execution. Implementations must propagate cancellation to tool
    /// calls and child processes.
    ///
    /// The scope is the **turn**, not the Session: cancelling while a turn runs ends that turn,
    /// and a later `prompt()` starts fresh. Cancelling an idle Session is a no-op rather than an
    /// error, so the call stays idempotent. Ending the Session itself is [`close`](Self::close).
    async fn cancel(&self) -> Result<(), AgentError>;

    /// Closes the Session and reclaims all of its resources (including the whole child
    /// process tree).
    async fn close(&self) -> Result<(), AgentError>;
}

/// Engine port: creates Sessions and reports its own health.
#[async_trait]
pub trait AgentEnginePort: Send + Sync {
    /// Stable Engine identifier, for example `acp:claude` or `llm:openai`.
    fn id(&self) -> &'static str;

    /// Creates a new Session with the given parameters.
    async fn create_session(
        &self,
        options: SessionOptions,
    ) -> Result<Box<dyn AgentSession>, AgentError>;

    /// Liveness probe: confirms the Engine is currently usable (optionally including
    /// version/protocol fingerprint checks).
    async fn health_check(&self) -> Result<(), AgentError>;

    /// Whether this Engine supports changing the effort tier at runtime.
    ///
    /// Defaults to `false`: callers must treat that as "unsupported", meaning `set_effort`
    /// returns `Ok(())`, logs at debug level and does not interrupt the session. Adapters
    /// only override it to `true` after confirming the capability.
    fn supports_dynamic_effort(&self) -> bool {
        false
    }
}

/// One tool call the model asked for, normalized before it reaches the executor.
///
/// Arguments stay a JSON **string**. `serde_json::Value` would put an unconstrained payload on a
/// Port signature, which spec §4.6 forbids; the adapter that owns the tool parses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRequest {
    /// Provider-assigned call id, echoed back in the tool result message.
    pub call_id: String,
    /// Normalized tool name (see `kernel/tool_name.rs`).
    pub normalized_name: String,
    /// Raw arguments as the model produced them.
    pub arguments_json: String,
}

/// Result of one tool call, in the shape the model expects back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallOutcome {
    /// Whether the call succeeded.
    pub ok: bool,
    /// Output as JSON text, already serialized by the executor.
    pub output_json: String,
}

/// Port that executes tool calls produced by an Engine.
///
/// Phase 1 has no tool chain yet (MCP arrives in Phase 2), so the only implementations live in
/// tests. Keeping it a Port now is what makes the loop testable without a real tool stack, and it
/// is the single place a Phase 2 permission check has to be inserted.
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    /// Executes one call.
    ///
    /// Returning `Err(ToolError::Failed)` or `InvalidArguments` does **not** abort the turn: the
    /// caller feeds the failure back to the model as the tool result. Only
    /// [`ToolError::Unavailable`] and a policy denial end the turn.
    async fn execute(&self, request: &ToolCallRequest) -> Result<ToolCallOutcome, ToolError>;
}

/// Permission handler port.
///
/// Every high-risk tool call must pass through it (spec §3.2 item 8). The Port only describes
/// the decision interface, not where policy comes from: policy may live in configuration, the
/// tool registry or human approval.
#[async_trait]
pub trait PermissionHandler: Send + Sync {
    /// Decides on one call request.
    async fn decide(
        &self,
        request: &PermissionRequest,
    ) -> Result<PermissionDecision, PermissionError>;
}
