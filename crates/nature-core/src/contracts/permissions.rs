// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 权限契约（规格 §4.4）。
//!
//! 权限判定必须基于**归一化后的工具名**，不能使用 Engine 提供的原始名称：
//! 原始名称可被伪造或与真实工具不一致，归一化是唯一可信的输入。

use serde::{Deserialize, Serialize};

use super::models::{Lane, SessionId, TaskId};

/// 单次权限判定的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PermissionDecision {
    /// 仅本次允许。
    AllowOnce,
    /// 拒绝，并给出可记录的原因。
    Deny {
        /// 拒绝原因（面向日志，不得包含原始输入中的敏感内容）。
        reason: String,
    },
}

/// 工具/操作的静态权限等级。
///
/// 等级来自工具注册表；`AskHuman` 还必须经过审批流程，`HardDeny` 在执行层直接拒绝，
/// 不只是隐藏入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionLevel {
    /// 无需人工确认，但仍会记录。
    AutoAllow,
    /// 硬拒绝：即使 Engine 坚持调用也不执行。
    HardDeny,
    /// 需要人工审批。
    AskHuman,
}

/// 一次权限判定请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// 发起调用的 Session。
    pub session_id: SessionId,
    /// 所属 Task；Chat Lane 的请求没有 Task。
    pub task_id: Option<TaskId>,
    /// 发起调用的轨道，决定后续锁与审批语义。
    pub lane: Lane,
    /// 归一化后的工具名，权限判定只看这个字段。
    pub normalized_tool_name: String,
    /// Engine 给出的原始输入（原样保存用于审计，不得写入普通日志）。
    pub raw_input: String,
    /// 调用发生的工作目录。
    pub workdir: String,
    /// 工具所属的 MCP Server（内置工具为 `None`）。
    pub mcp_server: Option<String>,
}

impl PermissionRequest {
    /// 该请求是否来自 Task Lane。
    pub const fn is_task_lane(&self) -> bool {
        matches!(self.lane, Lane::Task)
    }
}
