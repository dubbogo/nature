// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 推理档位路由器（规格 §2.3）。
//!
//! 输入是「轨道 + 复杂度 + 可选的用户显式指令 + 策略上限」，输出是一个明确的档位
//! 以及得出它的原因。规则是纯函数、可穷尽测试，不读环境、不做 IO。
//!
//! # 规则（按优先级）
//!
//! 1. **显式指令优先**：用户显式指定档位时以它为准，但仍受策略上限约束。
//! 2. **按轨道与复杂度分档**：
//!
//!    | 轨道 | Trivial | Routine | Complex |
//!    | ---- | ------- | ------- | ------- |
//!    | Chat | Low     | Low     | Medium  |
//!    | Task | Low     | Medium  | High    |
//!
//!    Chat 轨道默认不升到 `High`：交互式会话追求首字延迟，复杂对话给 `Medium`
//!    足够；真需要重推理的场景应派发到 Task Lane。
//! 3. **无复杂度信号**：使用 [`EffortPolicy::default_tier`]。
//! 4. **策略上限**：任何结果都会被裁剪到 [`EffortPolicy::max_tier`]，并把
//!    [`EffortReason`] 标记为「被裁剪」，便于观察成本策略是否在生效。
//!
//! # 与 `set_effort` 的关系
//!
//! 路由只决定**请求**哪一档；真正下发由 `AgentSession::set_effort` 完成。
//! Engine 不支持动态档位时 `set_effort` 返回 `Ok(())` 并忽略本次设置，
//! 不会因为路由结果而中断会话（规格 §2.3）。

use crate::contracts::models::{EffortTier, Lane};

/// 任务复杂度信号，由调用方在派发前判定。
///
/// 它是路由输入而不是领域状态，因此不进入 `contracts`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Complexity {
    /// 轻量：闲聊、单次只读查询。
    Trivial,
    /// 常规：多步但路径清晰。
    Routine,
    /// 复杂：需要规划、跨文件修改或长链路推理。
    Complex,
}

/// 档位选择策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffortPolicy {
    /// 没有复杂度信号时使用的档位。
    pub default_tier: EffortTier,
    /// 全局上限，任何路由结果都不会超过它。
    pub max_tier: EffortTier,
}

impl EffortPolicy {
    /// 用给定默认档位与上限构造策略；默认档位会被裁剪到上限之内。
    pub const fn new(default_tier: EffortTier, max_tier: EffortTier) -> Self {
        Self {
            default_tier: default_tier.at_most(max_tier),
            max_tier,
        }
    }
}

impl Default for EffortPolicy {
    /// 默认策略：默认 `Low`，上限 `High`（不做额外成本限制）。
    fn default() -> Self {
        Self::new(EffortTier::Low, EffortTier::High)
    }
}

/// 得出最终档位的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffortReason {
    /// 用户显式指定，未被裁剪。
    Explicit,
    /// 用户显式指定，但被策略上限裁剪。
    ExplicitClamped,
    /// 由轨道 + 复杂度规则得出，未被裁剪。
    LaneRule,
    /// 无复杂度信号，使用策略默认档位（未被裁剪）。
    PolicyDefault,
    /// 规则结果被策略上限裁剪。
    PolicyClamped,
}

/// 一次路由结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoutedEffort {
    /// 最终档位。
    pub tier: EffortTier,
    /// 得出该档位的原因。
    pub reason: EffortReason,
}

impl RoutedEffort {
    /// 结果是否因策略上限而被下调。
    pub const fn was_clamped(&self) -> bool {
        matches!(
            self.reason,
            EffortReason::ExplicitClamped | EffortReason::PolicyClamped
        )
    }
}

/// 路由输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffortInput {
    /// 调用所属轨道。
    pub lane: Lane,
    /// 复杂度信号；`None` 表示调用方无法判断。
    pub complexity: Option<Complexity>,
    /// 用户显式指定的档位（例如 `/effort high`）。
    pub explicit: Option<EffortTier>,
}

impl EffortInput {
    /// 构造一个只带轨道与复杂度的输入。
    pub const fn new(lane: Lane, complexity: Complexity) -> Self {
        Self {
            lane,
            complexity: Some(complexity),
            explicit: None,
        }
    }

    /// 覆盖用户显式指定的档位。
    pub const fn with_explicit(mut self, tier: EffortTier) -> Self {
        self.explicit = Some(tier);
        self
    }
}

/// 档位路由器。持有策略，路由本身无状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffortRouter {
    policy: EffortPolicy,
}

impl EffortRouter {
    /// 用给定策略构造路由器。
    pub const fn new(policy: EffortPolicy) -> Self {
        Self { policy }
    }

    /// 当前策略。
    pub const fn policy(&self) -> EffortPolicy {
        self.policy
    }

    /// 计算档位。纯函数：同样输入必得同样输出。
    pub fn route(&self, input: &EffortInput) -> RoutedEffort {
        if let Some(explicit) = input.explicit {
            let tier = explicit.at_most(self.policy.max_tier);
            return RoutedEffort {
                tier,
                reason: if tier == explicit {
                    EffortReason::Explicit
                } else {
                    EffortReason::ExplicitClamped
                },
            };
        }

        let (base, reason) = match input.complexity {
            Some(complexity) => (lane_rule(input.lane, complexity), EffortReason::LaneRule),
            None => (self.policy.default_tier, EffortReason::PolicyDefault),
        };

        let tier = base.at_most(self.policy.max_tier);
        RoutedEffort {
            tier,
            reason: if tier == base {
                reason
            } else {
                EffortReason::PolicyClamped
            },
        }
    }
}

impl Default for EffortRouter {
    fn default() -> Self {
        Self::new(EffortPolicy::default())
    }
}

/// 轨道 + 复杂度的基准档位。
const fn lane_rule(lane: Lane, complexity: Complexity) -> EffortTier {
    match (lane, complexity) {
        (Lane::Chat, Complexity::Trivial | Complexity::Routine) => EffortTier::Low,
        (Lane::Chat, Complexity::Complex) => EffortTier::Medium,
        (Lane::Task, Complexity::Trivial) => EffortTier::Low,
        (Lane::Task, Complexity::Routine) => EffortTier::Medium,
        (Lane::Task, Complexity::Complex) => EffortTier::High,
    }
}
