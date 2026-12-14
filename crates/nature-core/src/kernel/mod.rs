// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Local rules and policy: deterministic, IO-free.
//!
//! Phase 0 shipped `effort_router`; Phase 1 adds the engine routing policy (`routing`), the
//! tool-name normalization rules (`tool_name`) and the fail-closed permission policy
//! (`permission`) that holds until the approval flow lands. `context_budget`, `tool_registry` and
//! `event_bus` land when they are first needed, in Phase 5 (context) and Phase 2 (tools/events).

pub mod effort_router;
pub mod permission;
pub mod routing;
pub mod tool_name;
