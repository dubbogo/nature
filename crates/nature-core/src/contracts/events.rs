// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 事件契约。
//!
//! [`AgentEvent`] 表示 Agent Session 的执行事件，[`DomainEvent`] 表示 Task、审批等
//! 领域状态变化。两者语义不同，不能混用，也不允许退化成
//! `kind: String + payload: serde_json::Value`（规格 §4.1）。

use serde::{Deserialize, Serialize};

use super::models::{ApprovalId, TaskId, TaskStatus};

/// Agent Session 执行事件。
///
/// 事件类型在编译期确定，由 Adapter 负责把 ACP 或模型 API 的原始事件转换到这里。
/// 序列化采用内部标签（`type` 字段），使持久化格式稳定、可按类型演进且不引入自由
/// JSON 载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    /// 增量文本输出。
    TextDelta {
        /// 本次新增的文本片段。
        text: String,
    },
    /// 增量推理/思维摘要输出（不保证所有 Engine 都提供）。
    ThoughtDelta {
        /// 本次新增的推理摘要片段。
        text: String,
    },
    /// 工具调用开始。
    ToolStarted {
        /// Engine 侧的工具调用标识，用于与 [`AgentEvent::ToolCompleted`] 配对。
        call_id: String,
        /// 归一化后的工具名。权限判定只认这个字段，不认原始名字。
        normalized_name: String,
    },
    /// 工具调用结束。
    ToolCompleted {
        /// 与 [`AgentEvent::ToolStarted`] 相同的调用标识。
        call_id: String,
        /// 调用是否成功。
        ok: bool,
    },
    /// 一次 turn 正常完成。
    Completed,
    /// 一次 turn 失败。
    Failed {
        /// 面向日志与运维的失败原因（不得包含凭据或完整提示内容）。
        message: String,
    },
}

impl AgentEvent {
    /// 是否为结束一次 turn 的事件。
    pub const fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed { .. })
    }

    /// 稳定的事件类型名，用于日志与指标标签。
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::TextDelta { .. } => "text_delta",
            Self::ThoughtDelta { .. } => "thought_delta",
            Self::ToolStarted { .. } => "tool_started",
            Self::ToolCompleted { .. } => "tool_completed",
            Self::Completed => "completed",
            Self::Failed { .. } => "failed",
        }
    }
}

/// 领域状态变化事件。
///
/// 与 [`AgentEvent`] 分开，是因为两者的消费方与持久化位置不同：领域事件要进入
/// Task 事件账本并与状态变更同事务提交（Phase 4），Session 事件只用于流式展示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DomainEvent {
    /// Task 状态发生迁移。
    TaskStatusChanged {
        /// 发生迁移的 Task。
        task_id: TaskId,
        /// 迁移前状态。
        from: TaskStatus,
        /// 迁移后状态。
        to: TaskStatus,
    },
    /// Task 需要人工审批。
    ApprovalRequested {
        /// 发起审批的 Task。
        task_id: TaskId,
        /// 本次审批的标识，后续批准/拒绝都引用它。
        approval_id: ApprovalId,
    },
    /// 审批已由人工作出决定。
    ApprovalResolved {
        /// 发起审批的 Task。
        task_id: TaskId,
        /// 本次审批的标识。
        approval_id: ApprovalId,
        /// 是否批准。
        granted: bool,
    },
}
