// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Local rules and policy: deterministic, IO-free.
//!
//! Phase 0 contains EffortRouter only; `context_budget`, `tool_registry` and `event_bus`
//! land when they are first needed, in Phase 5 (context) and Phase 2 (tools/events).

pub mod effort_router;
