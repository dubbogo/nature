// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! HTTP protocol adapters.

pub mod health_api;
pub mod task_api;
pub mod watchdog_api;

pub use health_api::{health_router, service_router};
pub use task_api::router as task_router;
pub use watchdog_api::TaskWatchdogEvent;
