// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 分层错误模型（规格 §4.5）。
//!
//! 核心契约只暴露这些领域错误；Adapter 负责把底层错误映射进来并保留必要上下文，
//! 因此这里**不允许**出现 `sqlx::Error`、`reqwest::Error`、RMCP 或 ACP SDK 的类型。
//! 错误信息用于日志与运维，不得包含凭据、完整提示或模型输出。

use thiserror::Error;

/// Agent Session / Engine 交互失败。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AgentError {
    /// Engine 当前不可用（未启动、已崩溃或健康检查失败）。
    #[error("engine unavailable: {reason}")]
    EngineUnavailable {
        /// 失败原因。
        reason: String,
    },
    /// Session 已关闭，不能再接受 Prompt。
    #[error("session {session_id} is closed")]
    SessionClosed {
        /// 已关闭的 Session。
        session_id: String,
    },
    /// 操作因取消而中止。
    #[error("operation cancelled")]
    Cancelled,
    /// Engine 返回了不符合协议的数据。
    #[error("protocol violation: {reason}")]
    Protocol {
        /// 违规细节。
        reason: String,
    },
    /// 操作超时。
    #[error("timed out after {millis} ms")]
    Timeout {
        /// 超时阈值（毫秒）。
        millis: u64,
    },
    /// 权限判定拒绝或失败。
    #[error("permission error: {0}")]
    Permission(#[from] PermissionError),
}

/// Engine 生命周期与能力错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EngineError {
    /// 未注册该 id 的 Engine。
    #[error("engine {engine} is not registered")]
    NotFound {
        /// Engine 标识。
        engine: String,
    },
    /// Engine 启动失败（可执行文件缺失、握手失败等）。
    #[error("engine {engine} failed to start: {reason}")]
    StartupFailed {
        /// Engine 标识。
        engine: String,
        /// 失败原因。
        reason: String,
    },
    /// 健康检查未通过。
    #[error("engine {engine} is unhealthy: {reason}")]
    Unhealthy {
        /// Engine 标识。
        engine: String,
        /// 失败原因。
        reason: String,
    },
    /// Engine 不支持请求的能力。
    #[error("engine {engine} does not support {capability}")]
    UnsupportedCapability {
        /// Engine 标识。
        engine: String,
        /// 能力名，例如 `dynamic_effort`。
        capability: String,
    },
}

/// 权限判定相关错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PermissionError {
    /// 策略拒绝。
    #[error("tool {tool} denied: {reason}")]
    Denied {
        /// 归一化工具名。
        tool: String,
        /// 拒绝原因。
        reason: String,
    },
    /// 工具名未通过归一化校验，必须按硬拒绝处理。
    #[error("invalid tool name {name}: {reason}")]
    InvalidToolName {
        /// 原始或归一化失败的名称。
        name: String,
        /// 失败原因。
        reason: String,
    },
    /// 权限处理器自身不可用。
    #[error("permission handler unavailable: {reason}")]
    HandlerUnavailable {
        /// 失败原因。
        reason: String,
    },
}

/// Task 状态机与生命周期错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TaskError {
    /// 非法的状态迁移。
    ///
    /// 终态没有任何出边、挂起态不能直接续跑到 `Running`，这两类情况同样由
    /// 本变体表达：`from`/`to` 已经足以定位问题，无需另设变体。
    #[error("illegal transition: {from} -> {to}")]
    IllegalTransition {
        /// 当前状态。
        from: &'static str,
        /// 期望进入的状态。
        to: &'static str,
    },
}

/// 持久化层错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum StorageError {
    /// 数据库不可用。
    #[error("storage unavailable: {reason}")]
    Unavailable {
        /// 失败原因。
        reason: String,
    },
    /// 并发写冲突。
    #[error("write conflict on {resource}")]
    Conflict {
        /// 冲突资源。
        resource: String,
    },
    /// 记录不存在。
    #[error("{entity} {id} not found")]
    NotFound {
        /// 实体名。
        entity: String,
        /// 实体标识。
        id: String,
    },
    /// 数据损坏或违反约束。
    #[error("storage corruption: {reason}")]
    Corrupt {
        /// 失败原因。
        reason: String,
    },
}

/// 资源锁错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum LockError {
    /// 资源被其他 Task 占用。
    #[error("resource {key} is held by task {owner}")]
    Conflict {
        /// 资源键。
        key: String,
        /// 当前持有者。
        owner: String,
    },
    /// 在预算内没有拿到锁。
    #[error("timed out acquiring {count} resource(s) after {millis} ms")]
    Timeout {
        /// 申请的资源数量。
        count: usize,
        /// 等待阈值（毫秒）。
        millis: u64,
    },
    /// 释放/续期时发现调用方并非持有者。
    #[error("task {task_id} does not own resource {key}")]
    NotOwner {
        /// 调用方 Task。
        task_id: String,
        /// 资源键。
        key: String,
    },
}

/// 审批与票据错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ApprovalError {
    /// 审批记录不存在。
    #[error("approval {approval_id} not found")]
    NotFound {
        /// 审批标识。
        approval_id: String,
    },
    /// 审批已过期。
    #[error("approval {approval_id} expired")]
    Expired {
        /// 审批标识。
        approval_id: String,
    },
    /// 一次性票据已被消费。
    #[error("ticket for approval {approval_id} already consumed")]
    AlreadyConsumed {
        /// 审批标识。
        approval_id: String,
    },
    /// 审批对象已变化（版本不一致），旧批准不再适用。
    #[error("approval {approval_id} is stale (expected version {expected}, found {found})")]
    StaleVersion {
        /// 审批标识。
        approval_id: String,
        /// 期望版本。
        expected: u64,
        /// 实际版本。
        found: u64,
    },
    /// 审批状态不允许该操作。
    #[error("approval {approval_id} cannot move {from} -> {to}")]
    IllegalTransition {
        /// 审批标识。
        approval_id: String,
        /// 当前状态。
        from: &'static str,
        /// 目标状态。
        to: &'static str,
    },
    /// 内容摘要与批准时不一致。
    #[error("content hash mismatch for approval {approval_id}")]
    HashMismatch {
        /// 审批标识。
        approval_id: String,
    },
}
