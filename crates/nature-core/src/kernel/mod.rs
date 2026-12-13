// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 本地规则与策略：确定性、无 IO。
//!
//! Phase 0 只包含 EffortRouter；`context_budget`、`tool_registry`、`event_bus`
//! 分别在 Phase 5（上下文）与 Phase 2（工具/事件）首次需要时落地。

pub mod effort_router;
