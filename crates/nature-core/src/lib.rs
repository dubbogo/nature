// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! nature-core: core contracts and pure domain logic for the Agent execution lifecycle.
//!
//! Layering and dependency direction are enforced by `tools/archcheck`
//! (binary `nature-archcheck`, spec §3.2):
//!
//! - [`contracts`]: Ports and shared types; depends on no infrastructure crate;
//! - [`domain`]: deterministic domain logic (Task state machine); depends on `contracts` only;
//! - [`kernel`]: local rules and policy (effort routing); depends on `contracts`/`domain` only;
//! - [`bootstrap`]: configuration loading and (in later phases) the single composition point.
//!
//! Phase 0 ships the skeleton and the contracts only: no Engine adapter, no persistence,
//! no scheduler.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod bootstrap;
pub mod contracts;
pub mod domain;
pub mod kernel;

/// Version of this crate (from `Cargo.toml`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
