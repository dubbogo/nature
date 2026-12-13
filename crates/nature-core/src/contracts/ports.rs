// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Ports：核心对基础设施的唯一接口面。
//!
//! 约束（规格 §4.6）：
//!
//! - 参数与返回值只允许基础类型、领域枚举/newtype、领域错误与 `Result`；
//! - 不得出现 `sqlx`、`rusqlite`、`reqwest`、`rmcp`、`agent_client_protocol` 的类型；
//! - 不得传进或返回事务句柄；需要「同一事务」语义时由 Adapter 在自己的实现内部保证。
//!
//! `scripts/check_architecture.py` 会机械校验前两条，不依赖人工自觉。

use async_trait::async_trait;
use tokio::sync::mpsc;

use super::errors::{AgentError, PermissionError};
use super::events::AgentEvent;
use super::models::{EffortTier, Lane};
use super::permissions::{PermissionDecision, PermissionRequest};

/// 创建 Session 的参数。
///
/// Phase 0 只是最小集合；Phase 1 按官方 SDK 的实际能力增补字段，但**新增字段必须是
/// 领域类型或基础类型**，不能把 SDK 的配置结构直接透传到契约层。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOptions {
    /// Session 所属轨道。
    pub lane: Lane,
    /// 工作目录（任务可见的根路径）。
    pub workdir: String,
    /// 初始推理档位。
    pub effort: EffortTier,
    /// 指定模型；`None` 表示由 Engine 决定。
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

/// 一个已建立的 Agent Session。
///
/// 生命周期与并发约束：同一 Session 同一时刻只允许一个活动 Prompt（规格 §7.2），
/// 该约束由调用方（ChatSessionPool / TaskLane）保证，Ports 不重复实现。
#[async_trait]
pub trait AgentSession: Send + Sync {
    /// Session 标识。
    fn session_id(&self) -> &str;

    /// 发送一轮 Prompt，并通过 `event_tx` 流式回传执行事件。
    ///
    /// 返回值为该轮次的最终文本结果。`event_tx` 关闭后实现应停止推送事件。
    async fn prompt(
        &self,
        input: String,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<String, AgentError>;

    /// 调整推理档位。
    ///
    /// 返回 `Ok(())` 只表示 **Runtime 接受了设置请求**，不代表底层模型一定按该档位
    /// 推理。Engine 不支持动态档位时同样返回 `Ok(())`，并忽略本次设置（规格 §2.3）。
    async fn set_effort(&self, tier: EffortTier) -> Result<(), AgentError>;

    /// 取消当前执行。实现必须把取消传播到工具调用与子进程。
    async fn cancel(&self) -> Result<(), AgentError>;

    /// 关闭 Session 并回收其全部资源（含整棵子进程树）。
    async fn close(&self) -> Result<(), AgentError>;
}

/// Engine 端口：负责创建 Session 并报告自身健康状态。
#[async_trait]
pub trait AgentEnginePort: Send + Sync {
    /// Engine 的稳定标识，例如 `acp:claude` 或 `llm:openai`。
    fn id(&self) -> &'static str;

    /// 按给定参数创建一个新 Session。
    async fn create_session(
        &self,
        options: SessionOptions,
    ) -> Result<Box<dyn AgentSession>, AgentError>;

    /// 探活：确认 Engine 当前可用（可选地包含版本/协议指纹校验）。
    async fn health_check(&self) -> Result<(), AgentError>;

    /// 该 Engine 是否支持运行时修改推理档位。
    ///
    /// 默认 `false`：调用方必须按「不支持」处理，即 `set_effort` 返回 `Ok(())`、
    /// 记录 debug 日志并且不中断会话。Adapter 在确认能力后才覆盖为 `true`。
    fn supports_dynamic_effort(&self) -> bool {
        false
    }
}

/// 权限处理器端口。
///
/// 所有高风险工具调用都必须经过它（规格 §3.2 第 8 条）。Ports 只描述判定接口，
/// 不描述策略来源：策略可以来自配置、工具注册表或人工审批。
#[async_trait]
pub trait PermissionHandler: Send + Sync {
    /// 对一次调用请求作出判定。
    async fn decide(
        &self,
        request: &PermissionRequest,
    ) -> Result<PermissionDecision, PermissionError>;
}
