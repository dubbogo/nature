// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Engine adapters (spec §2.2, RFC 0012).
//!
//! Phase 1 ships the registry and the router here; the ACP and model-provider engines land in
//! the following changes of the same phase.

pub mod registry;
pub mod router;
