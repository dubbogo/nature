// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! HTTP protocol adapters.

pub mod task_api;
pub mod watchdog_api;

pub use task_api::router;
pub use watchdog_api::TaskWatchdogEvent;
