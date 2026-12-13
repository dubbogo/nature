// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 基础领域模型：执行轨道、推理档位、Task 状态与标识类型。
//!
//! 这些类型是核心公共词汇，Ports 签名、事件与错误只能使用它们或基础类型，
//! 不允许退化为自由字符串或 `serde_json::Value`（规格 §4.1、§4.6）。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 执行轨道。
///
/// Chat Lane 承载交互式短会话（默认只读工作区），Task Lane 承载后台长任务
/// （持有资源锁、可进入审批与恢复）。两者的锁、审批与恢复语义不同，不能混用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    /// 交互式对话轨道。
    Chat,
    /// 后台任务轨道。
    Task,
}

impl Lane {
    /// 稳定的字符串表示，用于日志、事件与持久化。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Task => "task",
        }
    }
}

impl fmt::Display for Lane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 推理档位。
///
/// 顺序即强弱：`Low < Medium < High`。`EffortRouter` 依赖该顺序做策略上限裁剪。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffortTier {
    /// 低档：快速响应，适合闲聊与轻量只读操作。
    Low,
    /// 中档：常规任务，兼顾质量与延迟。
    Medium,
    /// 高档：复杂任务，允许更长的推理时间。
    High,
}

impl EffortTier {
    /// 稳定的字符串表示。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// 取两者中较弱的一档，用于策略上限裁剪。
    pub const fn at_most(self, ceiling: Self) -> Self {
        if (self as u8) < (ceiling as u8) {
            self
        } else {
            ceiling
        }
    }
}

impl fmt::Display for EffortTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Task 生命周期状态（规格 §8）。
///
/// `Completed` / `Failed` / `Cancelled` 是终态；`NeedsHumanCheck` **不是**终态，
/// 而是停止自动执行、等待人工决策的挂起态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// 已创建，尚未入队。
    Created,
    /// 等待调度器分配资源。
    Queued,
    /// 已获得资源并正在执行。
    Running,
    /// 等待人工审批（此时不持有资源锁）。
    WaitingApproval,
    /// 执行成功（终态）。
    Completed,
    /// 执行失败（终态）。
    Failed,
    /// 已取消（终态）。
    Cancelled,
    /// 无法证明可以安全自动继续，挂起等待人工决策。
    NeedsHumanCheck,
}

impl TaskStatus {
    /// 全部状态，供状态机与测试做穷尽遍历。
    pub const ALL: [Self; 8] = [
        Self::Created,
        Self::Queued,
        Self::Running,
        Self::WaitingApproval,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
        Self::NeedsHumanCheck,
    ];

    /// 稳定字符串表示，用于错误信息、事件与持久化。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingApproval => "waiting_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::NeedsHumanCheck => "needs_human_check",
        }
    }

    /// 是否为终态。终态没有任何出边。
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    /// 是否为等待人工决策的挂起态。
    ///
    /// 挂起态不是终态，但调度器不得自动把它重新入队。
    pub const fn is_suspended(self) -> bool {
        matches!(self, Self::NeedsHumanCheck)
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 生成一个基于 `String` 的领域标识 newtype。
///
/// 用 newtype 而不是裸 `String`，是为了让 Ports 签名在类型层面区分不同实体，
/// 又不能把底层存储或 UUID 库的细节带进契约（规格 §4.6）。
macro_rules! id_newtype {
    ($name:ident, $what:literal) => {
        #[doc = concat!("", $what, "标识。")]
        ///
        /// 只承载不透明字符串，生成规则由上层决定（Phase 0 不引入 UUID 依赖）。
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            #[doc = concat!("用给定字符串构造 ", stringify!($name), "。")]
            pub fn new(raw: impl Into<String>) -> Self {
                Self(raw.into())
            }

            /// 以字符串切片查看内部值。
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(raw: &str) -> Self {
                Self::new(raw)
            }
        }
    };
}

id_newtype!(TaskId, "Task ");
id_newtype!(SessionId, "Agent Session ");
id_newtype!(OperationId, "副作用 Operation ");
id_newtype!(ApprovalId, "审批 ");
