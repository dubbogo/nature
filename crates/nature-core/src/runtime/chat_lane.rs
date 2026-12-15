// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Chat Lane enforcement and Task dispatch.

use std::sync::Arc;

use crate::contracts::errors::AgentError;
use crate::contracts::models::SessionId;
use crate::contracts::ports::{AgentEnginePort, ToolCallRequest, ToolExecutor};
use crate::kernel::tool_registry::InternalToolRegistry;
use crate::runtime::chat_pool::{ChatPrompt, ChatSessionPool};
use crate::runtime::task_lane::{TaskLane, TaskSpec};

/// Interactive Lane with a read-only tool boundary.
pub struct ChatLane {
    sessions: ChatSessionPool,
    registry: Arc<InternalToolRegistry>,
    tools: Arc<dyn ToolExecutor>,
    task_lane: Option<TaskLane>,
}

impl ChatLane {
    /// Creates a Chat Lane; Task dispatch is disabled until [`Self::with_task_lane`] is used.
    pub fn new(
        engine: Arc<dyn AgentEnginePort>,
        workdir: String,
        registry: InternalToolRegistry,
        tools: Arc<dyn ToolExecutor>,
    ) -> Self {
        Self {
            sessions: ChatSessionPool::new(engine, workdir),
            registry: Arc::new(registry),
            tools,
            task_lane: None,
        }
    }

    /// Enables dispatch of side-effecting work to the Task Lane.
    pub fn with_task_lane(mut self, task_lane: TaskLane) -> Self {
        self.task_lane = Some(task_lane);
        self
    }

    /// Sends an interactive prompt through the Session pool.
    pub async fn prompt(
        &self,
        session_id: SessionId,
        input: String,
    ) -> Result<ChatPrompt, AgentError> {
        self.sessions.prompt(session_id, input).await
    }

    /// Dispatches one background Task.
    pub fn dispatch_task(
        &self,
        spec: TaskSpec,
    ) -> Result<crate::runtime::task_lane::TaskHandle, AgentError> {
        let lane = self
            .task_lane
            .as_ref()
            .ok_or_else(|| AgentError::EngineUnavailable {
                reason: "chat lane has no task lane".to_string(),
            })?;
        lane.submit(spec)
    }

    /// Executes only a Chat-visible, non-side-effecting tool.
    pub async fn execute_tool(&self, request: &ToolCallRequest) -> Result<(), AgentError> {
        let Some(spec) = self.registry.get(&request.normalized_name) else {
            return Err(AgentError::Permission(
                crate::contracts::errors::PermissionError::InvalidToolName {
                    name: request.normalized_name.clone(),
                    reason: "tool is not registered".to_string(),
                },
            ));
        };
        if !spec.allows_lane(crate::contracts::models::Lane::Chat)
            || spec.side_effect != crate::kernel::tool_registry::SideEffect::None
        {
            return Err(AgentError::Permission(
                crate::contracts::errors::PermissionError::Denied {
                    tool: request.normalized_name.clone(),
                    reason: "chat lane only permits read-only chat tools".to_string(),
                },
            ));
        }
        self.tools
            .execute(request)
            .await
            .map(|_| ())
            .map_err(|error| AgentError::EngineUnavailable {
                reason: error.to_string(),
            })
    }
}
