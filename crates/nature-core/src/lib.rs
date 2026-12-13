// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! nature-core：Agent 执行生命周期的核心契约与纯领域逻辑。
//!
//! 分层与依赖方向由 `scripts/check_architecture.py` 强制（规格 §3.2）：
//!
//! - [`contracts`]：Ports 与公共类型，不依赖任何基础设施 crate；
//! - [`domain`]：确定性领域逻辑（Task 状态机），只依赖 `contracts`；
//! - [`kernel`]：本地规则与策略（推理档位路由），只依赖 `contracts`/`domain`；
//! - [`bootstrap`]：配置加载与（后续阶段的）唯一装配点。
//!
//! Phase 0 只交付骨架与契约：没有 Engine 适配、没有持久化、没有调度器。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod bootstrap;
pub mod contracts;
pub mod domain;
pub mod kernel;

/// 当前 crate 的版本号（来自 `Cargo.toml`）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
