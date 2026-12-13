// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Task 状态机（规格 §8）。
//!
//! 这里是 Task 状态迁移的**唯一**权威实现：任何状态变更都必须经过
//! [`TaskStateMachine::transition`]，非法迁移返回 [`TaskError::IllegalTransition`]，
//! 不允许在其他地方直接置位。
//!
//! 两条容易写错的规则：
//!
//! - `Running -> Queued` **不合法**。回到队列只能经由 `WaitingApproval` 或
//!   `NeedsHumanCheck` 的显式决策路径。
//! - `NeedsHumanCheck` 不是终态，但没有到 `Running` 的直接边：人工决定恢复时必须
//!   先回到 `Queued`，重新走资源获取与工作区校验（§8.3）。

use crate::contracts::errors::TaskError;
use crate::contracts::models::TaskStatus;

/// 规格 §8.2 允许的全部状态迁移。
///
/// 与 [`is_allowed`] 必须保持一致，测试会逐条比对两者。
pub const LEGAL_TRANSITIONS: [(TaskStatus, TaskStatus); 15] = [
    (TaskStatus::Created, TaskStatus::Queued),
    (TaskStatus::Created, TaskStatus::Cancelled),
    (TaskStatus::Queued, TaskStatus::Running),
    (TaskStatus::Queued, TaskStatus::Cancelled),
    (TaskStatus::Running, TaskStatus::WaitingApproval),
    (TaskStatus::Running, TaskStatus::Completed),
    (TaskStatus::Running, TaskStatus::Failed),
    (TaskStatus::Running, TaskStatus::Cancelled),
    (TaskStatus::Running, TaskStatus::NeedsHumanCheck),
    (TaskStatus::WaitingApproval, TaskStatus::Running),
    (TaskStatus::WaitingApproval, TaskStatus::Queued),
    (TaskStatus::WaitingApproval, TaskStatus::NeedsHumanCheck),
    (TaskStatus::WaitingApproval, TaskStatus::Cancelled),
    (TaskStatus::NeedsHumanCheck, TaskStatus::Queued),
    (TaskStatus::NeedsHumanCheck, TaskStatus::Cancelled),
];

/// 判断 `from -> to` 是否为合法迁移。
///
/// 合法边只来自规格 §8.2 的转换表；其余组合（含自迁移、终态出边、跳步）一律拒绝。
pub const fn is_allowed(from: TaskStatus, to: TaskStatus) -> bool {
    use TaskStatus::{
        Cancelled, Completed, Created, Failed, NeedsHumanCheck, Queued, Running, WaitingApproval,
    };

    matches!(
        (from, to),
        (Created, Queued)
            | (Created, Cancelled)
            | (Queued, Running)
            | (Queued, Cancelled)
            | (Running, WaitingApproval)
            | (Running, Completed)
            | (Running, Failed)
            | (Running, Cancelled)
            | (Running, NeedsHumanCheck)
            | (WaitingApproval, Running)
            | (WaitingApproval, Queued)
            | (WaitingApproval, NeedsHumanCheck)
            | (WaitingApproval, Cancelled)
            | (NeedsHumanCheck, Queued)
            | (NeedsHumanCheck, Cancelled)
    )
}

/// 持有 Task 当前状态的状态机。
///
/// 只保存状态本身，不持有 Task 标识与持久化句柄：身份与事务边界属于上层聚合，
/// 状态合法性属于这里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskStateMachine {
    status: TaskStatus,
}

impl TaskStateMachine {
    /// 新建一个处于 `Created` 的状态机。
    pub const fn new() -> Self {
        Self {
            status: TaskStatus::Created,
        }
    }

    /// 从既有状态恢复（用于崩溃后重建，不校验历史）。
    pub const fn from_status(status: TaskStatus) -> Self {
        Self { status }
    }

    /// 当前状态。
    pub const fn status(&self) -> TaskStatus {
        self.status
    }

    /// 当前状态是否允许迁移到 `to`。
    pub const fn can_transition(&self, to: TaskStatus) -> bool {
        is_allowed(self.status, to)
    }

    /// 当前状态的全部合法后继，供调度器与测试使用。
    pub fn allowed_next(&self) -> Vec<TaskStatus> {
        TaskStatus::ALL
            .into_iter()
            .filter(|to| is_allowed(self.status, *to))
            .collect()
    }

    /// 执行一次迁移。
    ///
    /// 成功返回新状态；非法迁移不改变内部状态并返回
    /// [`TaskError::IllegalTransition`]。
    pub fn transition(&mut self, to: TaskStatus) -> Result<TaskStatus, TaskError> {
        if !is_allowed(self.status, to) {
            return Err(TaskError::IllegalTransition {
                from: self.status.as_str(),
                to: to.as_str(),
            });
        }

        self.status = to;
        Ok(self.status)
    }
}

impl Default for TaskStateMachine {
    fn default() -> Self {
        Self::new()
    }
}
